"""Теги через mutagen: чтение, запись и поля, пришедшие из интерфейса."""

import importlib.util
import shutil
import struct
import subprocess
import wave
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]

#: Теги пишутся mutagen — он лежит во встроенном Python, а не в тестовом.
BUNDLED = ROOT / "src-tauri" / "resources" / "python" / "Lib" / "site-packages"
if importlib.util.find_spec("mutagen") is None and BUNDLED.is_dir():
    import sys

    sys.path.append(str(BUNDLED))

pytest.importorskip("mutagen", reason="mutagen есть только во встроенном Python")

from utils import tags  # noqa: E402
from utils.sidecar import _shared_tags  # noqa: E402

FIELDS = {
    "title": "Название",
    "artist": "Исполнитель",
    "album": "Альбом",
    "album_artist": "Альбом исполнитель",
    "date": "2024",
    "genre": "Hip-Hop",
    "track": 7,
}


@pytest.fixture(scope="module")
def samples(tmp_path_factory):
    """Короткие файлы нужных форматов: тишина из wave, перекодирование ffmpeg."""
    ffmpeg = shutil.which("ffmpeg") or str(ROOT / "src-tauri" / "resources" / "ffmpeg.exe")
    directory = tmp_path_factory.mktemp("tags")
    source = directory / "source.wav"
    with wave.open(str(source), "wb") as handle:
        handle.setnchannels(1)
        handle.setsampwidth(2)
        handle.setframerate(44100)
        handle.writeframes(struct.pack("<h", 0) * 22050)
    files = {}
    for name in ("a.mp3", "a.flac", "a.ogg", "a.m4a"):
        target = directory / name
        result = subprocess.run(
            [ffmpeg, "-nostdin", "-v", "error", "-i", str(source), "-y", str(target)],
            capture_output=True,
        )
        if result.returncode == 0:
            files[name] = target
    if len(files) != 4:
        pytest.skip(f"ffmpeg не создал все форматы: {sorted(files)}")
    return files


def test_round_trip_for_supported_formats(samples):
    for name, path in samples.items():
        copy = path.with_name("copy" + path.suffix)
        shutil.copy2(path, copy)
        tags.write_tags(str(copy), FIELDS)
        assert tags.read_tags(str(copy)) == FIELDS, name


def test_empty_field_keeps_tags_untouched(samples):
    name = next(iter(samples))
    path = samples[name]
    tags.write_tags(str(path), FIELDS)

    # Пустое поле — «не трогать»: обновляется только альбом.
    tags.write_tags(str(path), tags.normalize({"album": "Другой", "artist": ""}))
    result = tags.read_tags(str(path))
    assert result["album"] == "Другой"
    assert result["artist"] == "Исполнитель"
    assert result["track"] == 7

    # Пробел — удаление тега.
    tags.write_tags(str(path), tags.normalize({"artist": " ", "track": " "}))
    result = tags.read_tags(str(path))
    assert result["artist"] == ""
    assert result["track"] is None
    assert result["album"] == "Другой"


def test_shared_fields_keep_only_identical_values(samples):
    first = samples["a.mp3"]
    second = samples["a.flac"]
    tags.write_tags(str(first), FIELDS)
    tags.write_tags(str(second), dict(FIELDS, track=3, genre="Rock", album_artist=""))

    assert _shared_tags({"files": [str(first)]}) == FIELDS
    shared = _shared_tags({"files": [str(first), str(second)]})
    # Пустое поле — не общее значение, и в один файл, и в очередь.
    assert "album_artist" not in _shared_tags({"files": [str(second)]})
    assert "track" not in shared and "genre" not in shared
    assert shared["album"] == "Альбом"
    assert shared["date"] == "2024"


def test_missing_tags_read_as_empty(samples, tmp_path):
    copy = tmp_path / "empty.m4a"
    shutil.copy2(samples["a.m4a"], copy)
    tags.write_tags(str(copy), {field: None for field in tags.EMPTY})
    assert tags.read_tags(str(copy)) == tags.EMPTY


def test_normalize_validates_track():
    fields = tags.normalize({"title": "  Песня ", "track": "12"})
    assert fields["title"] == "Песня"
    assert fields["track"] == 12
    # Пустое поле не попадает в изменения, пробел — удаление.
    assert tags.normalize({"track": "", "title": ""}) == {}
    assert tags.normalize({"track": " "}) == {"track": None}
    assert tags.normalize({"title": " "}) == {"title": None}
    with pytest.raises(ValueError):
        tags.normalize({"track": "0"})
    with pytest.raises(ValueError):
        tags.normalize({"track": "первый"})
