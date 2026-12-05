"""Refresh only this client's pinned Moonlight source; run in tooling Compose."""
import json
from pathlib import Path
import shutil
import subprocess
import urllib.request

ROOT = Path('/workspace')
BUILD = ROOT / 'build'
(BUILD / 'tmp').mkdir(parents=True, exist_ok=True)


def get(url):
    request = urllib.request.Request(url, headers={'User-Agent': 'gameroom-client'})
    with urllib.request.urlopen(request, timeout=60) as response:
        return response.read()


repo = 'moonlight-stream/moonlight-common-c'
head = json.loads(get(f'https://api.github.com/repos/{repo}/commits/master'))
revision = head['sha']
checkout = BUILD / 'upstream-moonlight'
if not (checkout / '.git').exists():
    subprocess.run(['git', 'clone', '--no-checkout', f'https://github.com/{repo}.git', str(checkout)], check=True)
subprocess.run(['git', '-C', str(checkout), 'fetch', 'origin', 'master'], check=True)
subprocess.run(['git', '-C', str(checkout), 'checkout', '--detach', revision], check=True)
subprocess.run(['git', '-C', str(checkout), 'submodule', 'update', '--init', '--recursive'], check=True)
destination = ROOT / 'third_party/moonlight-common-c'
shutil.rmtree(destination)
shutil.copytree(checkout, destination, ignore=shutil.ignore_patterns('.git', '.github'))
(destination / 'UPSTREAM_REVISION').write_text(revision + '\n')

metadata = ROOT / 'dependencies.json'
provenance = json.loads(metadata.read_text()) if metadata.exists() else {}
provenance['moonlight'] = {'repository': repo, 'revision': revision, 'date': head['commit']['committer']['date']}
metadata.write_text(json.dumps(provenance, indent=2) + '\n')
print(json.dumps(provenance['moonlight'], indent=2))
