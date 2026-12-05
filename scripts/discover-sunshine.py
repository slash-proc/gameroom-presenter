"""Discover GameStream services on the local link without scanning host ports."""
import json
import socket
import struct
import time


def name(data, offset, depth=0):
    if depth > 16:
        raise ValueError('DNS compression loop')
    labels = []
    while True:
        length = data[offset]
        offset += 1
        if length == 0:
            return '.'.join(labels), offset
        if length & 0xC0 == 0xC0:
            target = ((length & 0x3F) << 8) | data[offset]
            suffix, _ = name(data, target, depth + 1)
            labels.append(suffix)
            return '.'.join(labels), offset + 1
        labels.append(data[offset:offset + length].decode('utf-8', 'replace'))
        offset += length


services, addresses = {}, {}
query = struct.pack('!HHHHHH', 1937, 0, 1, 0, 0, 0)
query += b''.join(bytes([len(part)]) + part.encode() for part in '_nvstream._tcp.local'.split('.')) + b'\0'
query += struct.pack('!HH', 12, 0x8001)
sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
sock.settimeout(1)
sock.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_TTL, 255)
sock.sendto(query, ('224.0.0.251', 5353))
deadline = time.monotonic() + 6
while time.monotonic() < deadline:
    try:
        data, peer = sock.recvfrom(65536)
        counts = struct.unpack_from('!HHHHHH', data)
        offset = 12
        for _ in range(counts[2]):
            _, offset = name(data, offset)
            offset += 4
        for _ in range(sum(counts[3:])):
            owner, offset = name(data, offset)
            kind, _, _, size = struct.unpack_from('!HHIH', data, offset)
            offset += 10
            end = offset + size
            if kind == 33:
                port = struct.unpack_from('!H', data, offset + 4)[0]
                target, _ = name(data, offset + 6)
                services[owner] = {'name': owner, 'hostname': target, 'http_port': port, 'responder': peer[0]}
            elif kind == 1 and size == 4:
                addresses[owner] = socket.inet_ntoa(data[offset:end])
            offset = end
    except socket.timeout:
        pass
    except (ValueError, IndexError, struct.error):
        pass
sock.close()
for service in services.values():
    service['address'] = addresses.get(service['hostname'], service['responder'])
print(json.dumps(list(services.values()), indent=2))
