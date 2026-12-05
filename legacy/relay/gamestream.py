"""Sunshine pairing and launch API; streaming is handled by moonlight-common-c.

Pairing follows Moonlight's challenge/response protocol. A saved certificate pins
the Sunshine host after the PIN exchange. No mouse, keyboard or gamepad calls.
"""
import base64
import datetime
import hashlib
import hmac
import http.client
import json
import os
from pathlib import Path
import secrets
import ssl
from urllib.parse import urlencode, parse_qsl
import uuid
import xml.etree.ElementTree as ET

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import padding, rsa
from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
from cryptography.x509.oid import NameOID


class GameStreamError(RuntimeError):
    pass


class Sunshine:
    def __init__(self, host, directory="data/pairing", http_port=47989):
        self.host = host
        self.directory = Path(directory)
        self.directory.mkdir(parents=True, exist_ok=True)
        self.http_port = http_port
        self.https_port = http_port - 5
        self.cert_path = self.directory / "client.crt"
        self.key_path = self.directory / "client.key"
        self.pin_path = self.directory / "sunshine.crt"
        self.id_path = self.directory / "unique-id"
        if not self.id_path.exists():
            self.id_path.write_text(secrets.token_hex(8))
        self.unique_id = self.id_path.read_text().strip()
        if not self.key_path.exists() or not self.cert_path.exists():
            self._create_identity()
        self.cert_bytes = self.cert_path.read_bytes()
        self.cert = x509.load_pem_x509_certificate(self.cert_bytes)
        self.key = serialization.load_pem_private_key(self.key_path.read_bytes(), password=None)
        self.server_cert = x509.load_pem_x509_certificate(self.pin_path.read_bytes()) if self.pin_path.exists() else None

    def _create_identity(self):
        key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
        name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "GameStream WSS relay")])
        now = datetime.datetime.now(datetime.timezone.utc)
        cert = (x509.CertificateBuilder().subject_name(name).issuer_name(name)
                .public_key(key.public_key()).serial_number(x509.random_serial_number())
                .not_valid_before(now - datetime.timedelta(days=1))
                .not_valid_after(now + datetime.timedelta(days=3650)).sign(key, hashes.SHA256()))
        self.cert_path.write_bytes(cert.public_bytes(serialization.Encoding.PEM))
        self.key_path.write_bytes(key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.TraditionalOpenSSL, serialization.NoEncryption()))
        self.key_path.chmod(0o600)

    def request(self, action, secure=True, timeout=30, **parameters):
        parameters = {"uniqueid": self.unique_id, "uuid": str(uuid.uuid4()), **parameters}
        path = f"/{action}?{urlencode(parameters)}"
        if secure:
            if self.server_cert is None:
                raise GameStreamError("Pair this relay with Sunshine first")
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
            context.check_hostname = False
            context.verify_mode = ssl.CERT_NONE  # exact certificate pin is checked below
            context.load_cert_chain(self.cert_path, self.key_path)
            connection = http.client.HTTPSConnection(self.host, self.https_port, context=context, timeout=timeout)
            connection.connect()
            actual = connection.sock.getpeercert(binary_form=True)
            expected = self.server_cert.public_bytes(serialization.Encoding.DER)
            if not hmac.compare_digest(actual, expected):
                connection.close()
                raise GameStreamError("Sunshine certificate changed; pair again")
        else:
            connection = http.client.HTTPConnection(self.host, self.http_port, timeout=timeout)
        try:
            connection.request("GET", path)
            response = connection.getresponse()
            body = response.read(1024 * 1024)
            if response.status != 200:
                raise GameStreamError(f"Sunshine {action}: HTTP {response.status}")
            root = ET.fromstring(body)
            if root.attrib.get("status_code", "200") != "200":
                raise GameStreamError(f"Sunshine {action}: {root.attrib.get('status_message', 'request failed')}")
            return root
        finally:
            connection.close()

    def server_info(self):
        root = self.request("serverinfo", secure=self.server_cert is not None)
        self.https_port = int(root.findtext("HttpsPort", str(self.https_port)))
        return root

    def apps(self):
        root = self.request("applist")
        return [{"id": int(app.findtext("ID")), "title": app.findtext("AppTitle", "Unknown")} for app in root.findall("App")]

    @staticmethod
    def _paired(root):
        if root.findtext("paired") != "1":
            raise GameStreamError("Sunshine declined pairing")

    def pair(self, pin, announce=None):
        if len(pin) != 4 or not pin.isascii() or not pin.isdigit():
            raise GameStreamError("The pairing PIN must contain four digits")
        info = self.request("serverinfo", secure=False)
        self.https_port = int(info.findtext("HttpsPort", str(self.https_port)))
        salt = secrets.token_bytes(16)
        aes_key = hashlib.sha256(salt + pin.encode()).digest()[:16]

        def crypt(data, encrypt=True):
            cipher = Cipher(algorithms.AES(aes_key), modes.ECB())
            operation = cipher.encryptor() if encrypt else cipher.decryptor()
            return operation.update(data) + operation.finalize()

        def step(**kwargs):
            root = self.request("pair", secure=False, timeout=120, devicename="GameStream WSS relay", updateState=1, **kwargs)
            self._paired(root)
            return root

        if announce:
            announce()
        cert_response = step(phrase="getservercert", salt=salt.hex(), clientcert=self.cert_bytes.hex())
        server_pem = bytes.fromhex(cert_response.findtext("plaincert", ""))
        server_cert = x509.load_pem_x509_certificate(server_pem)
        challenge = secrets.token_bytes(16)
        response = step(clientchallenge=crypt(challenge).hex())
        decoded = crypt(bytes.fromhex(response.findtext("challengeresponse", "")), False)
        if len(decoded) != 48:
            raise GameStreamError("Invalid Sunshine pairing challenge")
        secret = secrets.token_bytes(16)
        digest = hashlib.sha256(decoded[32:] + self.cert.signature + secret).digest()
        response = step(serverchallengeresp=crypt(digest).hex())
        proof = bytes.fromhex(response.findtext("pairingsecret", ""))
        if len(proof) != 272:
            raise GameStreamError("Invalid Sunshine pairing proof")
        server_cert.public_key().verify(proof[16:], proof[:16], padding.PKCS1v15(), hashes.SHA256())
        expected = hashlib.sha256(challenge + server_cert.signature + proof[:16]).digest()
        if not hmac.compare_digest(decoded[:32], expected):
            raise GameStreamError("Pairing PIN did not match")
        signature = self.key.sign(secret, padding.PKCS1v15(), hashes.SHA256())
        step(clientpairingsecret=(secret + signature).hex())
        self.server_cert = server_cert
        self._paired(self.request("pair", phrase="pairchallenge", devicename="GameStream WSS relay", updateState=1))
        self.pin_path.write_bytes(server_pem)

    def submit_pin(self, pin, username, password):
        # Optional local automation: no credentials are stored or printed.
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        context.check_hostname = False
        context.verify_mode = ssl.CERT_NONE
        connection = http.client.HTTPSConnection(self.host, self.http_port + 1, context=context, timeout=10)
        try:
            connection.request("POST", "/api/pin", json.dumps({"pin": pin, "name": "GameStream WSS relay"}), {
                "Authorization": "Basic " + base64.b64encode(f"{username}:{password}".encode()).decode(),
                "Content-Type": "application/json",
            })
            response = connection.getresponse()
            body = json.loads(response.read())
            if response.status != 200 or body.get("status") is not True:
                raise GameStreamError("Sunshine rejected automatic PIN submission")
        finally:
            connection.close()

    def launch(self, app_id, width, height, fps, launch_parameters="", codec="hevc"):
        info = self.server_info()
        if info.findtext("PairStatus") != "1":
            raise GameStreamError("Sunshine does not recognize this relay; pair it first")
        required = {"h264": 0x1, "hevc": 0x100, "av1": 0x10000}[codec]
        if int(info.findtext('ServerCodecModeSupport', '1')) & required == 0:
            raise GameStreamError(f"Sunshine does not advertise {codec.upper()} encoding support")
        key = secrets.token_bytes(16)
        iv = secrets.token_bytes(4) + bytes(12)
        parameters = dict(parse_qsl(launch_parameters.lstrip("?&")))
        parameters.update(appid=app_id, mode=f"{width}x{height}x{fps}", additionalStates=1,
                          sops=0, rikey=key.hex(), rikeyid=int.from_bytes(iv[:4], "big"),
                          localAudioPlayMode=1, surroundAudioInfo=(3 << 16) | 2,
                          remoteControllersBitmap=0, gcmap=0, continuousAudio=1)
        action = "resume" if info.findtext("currentgame", "0") != "0" else "launch"
        reply = self.request(action, timeout=120, **parameters)
        if reply.findtext("gamesession", reply.findtext("resume", "0")) == "0":
            raise GameStreamError("Sunshine could not start the requested stream")
        return {
            "version": info.findtext("appversion", "7.1.431.0"),
            "rtsp": reply.findtext("sessionUrl0", f"rtsp://{self.host}:48010"),
            "codec_mask": info.findtext("ServerCodecModeSupport", "1"),
            "key": key.hex(), "iv": iv.hex(),
        }
