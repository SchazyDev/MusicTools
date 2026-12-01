"""Конвертация через движок: качество доходит до ffmpeg, файлы переносятся."""

import threading

from pathlib import Path

from core.ffmpeg_utils import ConversionOutcome
from utils import sidecar


def _fake_convert(calls):
    def convert(path, temp_dir, fmt, quality, cancel_event, on_progress=None):
        calls.append((fmt, quality))
        output = Path(temp_dir) / (Path(path).stem + "." + fmt)
        output.write_bytes(b"data")
        return ConversionOutcome(
            path=str(output), canceled=False, error=None, duration_seconds=1.0
        )

    return convert


def test_convert_uses_requested_quality(tmp_path, monkeypatch):
    source = tmp_path / "input.wav"
    source.write_bytes(b"RIFF")
    destination = tmp_path / "out"
    destination.mkdir()

    calls = []
    monkeypatch.setattr(sidecar, "emit", lambda payload: None)
    monkeypatch.setattr(sidecar, "convert_audio_file", _fake_convert(calls))

    result = sidecar.convert(
        {
            "files": [str(source)],
            "format": "mp3",
            "quality": "192",
            "destination": str(destination),
        },
        1,
        threading.Event(),
    )

    assert calls == [("mp3", "192")]
    assert (destination / "input.mp3").is_file()
    assert result["path"] == str(destination)


def test_convert_defaults_to_mp3_bitrate(tmp_path, monkeypatch):
    source = tmp_path / "input.wav"
    source.write_bytes(b"RIFF")
    destination = tmp_path / "out"
    destination.mkdir()

    calls = []
    monkeypatch.setattr(sidecar, "emit", lambda payload: None)
    monkeypatch.setattr(sidecar, "convert_audio_file", _fake_convert(calls))

    sidecar.convert(
        {"files": [str(source)], "format": "mp3", "destination": str(destination)},
        2,
        threading.Event(),
    )

    assert calls == [("mp3", "320")]
