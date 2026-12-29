"""Fetch pinned upstream sing-box and mihomo builds for a local MimoTrip cores directory."""
import argparse
import concurrent.futures
import gzip
import hashlib
import os
from pathlib import Path
import shutil
import tarfile
import tempfile
import urllib.request
import zipfile


# SHA-256 of the original artifacts, as published in GitHub release assets.
SING = ('SagerNet/sing-box', 'v1.14.12', '650d5e3b99a446fb38e820fa87a49562e0c79eab868fff58618ac487a58e554c')
MIHO = ('MetaCubeX/mihomo', 'v1.19.36', '3972dc9744f6499f0f9b2dbf76696f2ae7ad8af9b23dde66d6af86c9dfb36986')
ASSETS = {
    'windows-amd64': (
        ('sing-box-1.14.12-windows-amd64.zip', '9ac21f14aa2b5e7c9f93109959403fcdbce16932af774e134c34f0ee0da89a47'),
        ('mihomo-windows-amd64-compatible-v1.19.36.zip', 'db4f54de11ebc2e8dcfeb1fe5bee722a4cdcafe66c5f79fc652a55ad98911609'),
    ),
    'linux-amd64': (
        ('sing-box-1.14.12-linux-amd64.tar.gz', '46c37c49897680f296d2af2b142ddc02fce6f9db139ffbf51b61389f6c22be2a'),
        ('mihomo-linux-amd64-compatible-v1.19.36.gz', 'fd5dffb1d8b3a9428fc63b42dc31c7620165cb46a76e0fe313eb1d41ef4d0f69'),
    ),
    'darwin-arm64': (
        ('sing-box-1.14.12-darwin-arm64.tar.gz', '3adef96d98ba1801b4f6af092a43f98d72bfffd773ce5b8a1e1f3b6f055c5e82'),
        ('mihomo-darwin-arm64-v1.19.36.gz', '49ef7ee8877093f645c1c3b233af7846411591fca2c02c95e9626ae558536acb'),
    ),
}


def sha256(path):
    digest = hashlib.sha256()
    with path.open('rb') as f:
        for block in iter(lambda: f.read(1024 * 1024), b''):
            digest.update(block)
    return digest.hexdigest()


def download(url, path, digest):
    with urllib.request.urlopen(url, timeout=60) as response, path.open('xb') as out:
        if not response.url.startswith('https://'):
            raise RuntimeError('insecure download redirect')
        shutil.copyfileobj(response, out)
    if sha256(path) != digest:
        raise RuntimeError(f'checksum mismatch for {path.name}')


def unpack(source, out):
    # Never extract archive paths, links, sample profiles or extra executables.
    with out.open('xb') as f:
        if source.suffix == '.zip':
            with zipfile.ZipFile(source) as archive:
                entry, = [n for n in archive.namelist() if n.lower().endswith('.exe')]
                with archive.open(entry) as src:
                    shutil.copyfileobj(src, f)
        elif source.name.endswith('.tar.gz'):
            with tarfile.open(source, 'r:gz') as archive:
                entry, = [n for n in archive if n.isfile() and Path(n.name).name == 'sing-box']
                with archive.extractfile(entry) as src:
                    shutil.copyfileobj(src, f)
        else:
            with gzip.open(source, 'rb') as src:
                shutil.copyfileobj(src, f)
    out.chmod(0o755)


def fetch(tmp, platform):
    files = []
    sources = ['Unmodified upstream binaries for local testing. See the adjacent licenses.']
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        downloads = []
        for (repo, tag, license_digest), (filename, digest) in zip((SING, MIHO), ASSETS[platform]):
            name = repo.split('/')[1]
            binary = tmp / (name + ('.exe' if platform.startswith('windows') else ''))
            license_file = tmp / (name + '-LICENSE')
            url = f'https://github.com/{repo}/releases/download/{tag}/{filename}'
            source = f'https://github.com/{repo}/tree/{tag}'
            downloads.append((pool.submit(download, url, tmp / filename, digest), tmp / filename, binary))
            downloads.append((pool.submit(download, f'https://raw.githubusercontent.com/{repo}/{tag}/LICENSE',
                                          license_file, license_digest), license_file, None))
            files += [binary, license_file]
            sources += ['', f'{name} {tag}', source, url, f'Archive SHA-256 {digest}']
        for handle, archive, binary in downloads:
            handle.result()
            if binary:
                unpack(archive, binary)
                sources.append(f'{binary.name} SHA-256 {sha256(binary)}')
    notice = tmp / 'engine-sources.txt'
    notice.write_text('\n'.join(sources) + '\n', encoding='utf-8')
    return files + [notice]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('platform', choices=ASSETS)
    parser.add_argument('directory', type=Path)
    args = parser.parse_args()
    dest = args.directory
    dest.mkdir(parents=True, exist_ok=True)
    if dest.is_symlink():
        raise RuntimeError('use a real cores directory')
    with tempfile.TemporaryDirectory(prefix='.engine-stage-', dir=dest) as tmp:
        files = fetch(Path(tmp), args.platform)
        for f in files:
            target = dest / f.name
            if target.is_symlink() or (target.exists() and sha256(target) != sha256(f)):
                raise RuntimeError(f'refusing to overwrite a different {target}')
        for f in files:
            target = dest / f.name
            if os.name == 'nt':
                # Python 3.13 makes temporary directories owner-only. A move
                # out of staging would retain that ACL on public binaries.
                with tempfile.NamedTemporaryFile(dir=dest, delete=False) as out:
                    pending = Path(out.name)
                try:
                    shutil.copyfile(f, pending)
                    pending.replace(target)
                finally:
                    pending.unlink(missing_ok=True)
            elif not target.exists():
                f.rename(target)
            print(f'{sha256(target)}  {target}')


if __name__ == '__main__':
    main()
