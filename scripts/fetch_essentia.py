"""Скачивает официальный Windows-экстрактор Essentia и сжимает его в xz.

Готовый `streaming_extractor_music.exe.xz` лежит в репозитории и встраивается
в exe. Скрипт нужен только чтобы обновить экстрактор или пересобрать архив.

    python scripts/fetch_essentia.py
"""

import hashlib
import io
import lzma
import pathlib
import urllib.request
import zipfile

URL = (
    "https://data.metabrainz.org/pub/musicbrainz/acousticbrainz/extractors/"
    "essentia-extractor-v2.1_beta2-1-ge3940c0-win-i686.zip"
)
ZIP_SHA1 = "271230742cb92ee16347478c763ed2454a1d4e01"
EXE_SHA256 = "1d8e52b9730ca744a288552919be75637a01b154fc3b591fd4259a15779de680"

root = pathlib.Path(__file__).resolve().parent.parent
target = root / "src-tauri" / "essentia" / "streaming_extractor_music.exe.xz"

print(f"скачивание: {URL}")
with urllib.request.urlopen(URL, timeout=120) as response:
    archive = response.read()

actual = hashlib.sha1(archive).hexdigest()
if actual != ZIP_SHA1:
    raise SystemExit(f"SHA-1 архива не совпал: {actual}")

with zipfile.ZipFile(io.BytesIO(archive)) as bundle:
    name = next(n for n in bundle.namelist() if n.endswith(".exe"))
    exe = bundle.read(name)

actual = hashlib.sha256(exe).hexdigest()
if actual != EXE_SHA256:
    raise SystemExit(f"SHA-256 exe не совпал: {actual}")

packed = lzma.compress(exe, format=lzma.FORMAT_XZ, preset=9 | lzma.PRESET_EXTREME)
target.write_bytes(packed)
print(f"exe: {len(exe) / 1048576:.1f} МБ, xz: {len(packed) / 1048576:.2f} МБ")
print(f"xz SHA-256: {hashlib.sha256(packed).hexdigest()}")
print(f"записано: {target}")
