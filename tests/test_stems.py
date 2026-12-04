"""Стемы через Demucs: выбор весов и разбор прогресса. Модель не запускается.

Запуск настоящего Demucs проверяется вручную в приложении: это минуты CPU.
`utils.stems` не импортирует torch, поэтому тесты идут и на системном Python.
"""

import os
from pathlib import Path

import pytest

from utils import stems  # noqa: E402


def feed(progress, *chunks):
    """Пишет куски вывода и учитывает хвост без перевода строки."""
    for chunk in chunks:
        progress.feed(chunk)
    progress.flush()


@pytest.fixture
def torch_homes(tmp_path, monkeypatch):
    """Два каталога: пустой (ресурсы) и с весами (профиль пользователя)."""
    resources = tmp_path / "resources" / "torch"
    resources.mkdir(parents=True)
    local = tmp_path / "local"
    profile = local / "MusicTools" / "torch"
    (profile / stems.CHECKPOINT_DIR).mkdir(parents=True)
    checkpoint = stems.CHECKPOINTS[stems.MODEL_4]
    (profile / stems.CHECKPOINT_DIR / checkpoint).write_bytes(b"th")
    monkeypatch.setattr(stems, "engine_root", lambda: str(tmp_path / "resources"))
    monkeypatch.setenv("LOCALAPPDATA", str(local))
    return resources, profile


def test_model_found_in_profile_when_resources_empty(torch_homes):
    _resources, profile = torch_homes
    assert stems.has_model(stems.MODEL_4)
    assert not stems.has_model(stems.MODEL_6)
    assert Path(stems.torch_home(stems.MODEL_4)) == profile


def test_no_model_without_checkpoint(tmp_path, monkeypatch):
    resources = tmp_path / "resources" / "torch"
    resources.mkdir(parents=True)
    monkeypatch.setattr(stems, "engine_root", lambda: str(tmp_path / "resources"))
    monkeypatch.setenv("LOCALAPPDATA", str(tmp_path / "local"))
    assert not stems.has_model(stems.MODEL_4)
    assert not stems.has_model(stems.MODEL_6)
    assert Path(stems.torch_home(stems.MODEL_4)) == resources


def test_candidates_start_with_resources(monkeypatch, tmp_path):
    monkeypatch.setattr(stems, "engine_root", lambda: str(tmp_path / "resources"))
    monkeypatch.setenv("LOCALAPPDATA", str(tmp_path / "local"))
    expected = [str(tmp_path / "resources" / "torch"), str(tmp_path / "local" / "MusicTools" / "torch")]
    assert stems._torch_candidates() == expected


@pytest.mark.skipif(not os.environ.get("LOCALAPPDATA"), reason="нет LOCALAPPDATA")
def test_candidates_include_profile():
    paths = stems._torch_candidates()
    assert paths[0] == os.path.join(stems.engine_root(), "torch")
    assert paths[1].endswith(os.path.join("MusicTools", "torch"))


def test_progress_reads_percent_and_caps_at_99():
    progress = stems._Progress()
    feed(progress, b"  0%|  | 0.0/5.85 [00:00<?, ?it/s]\n")
    assert progress.get() == 0
    feed(progress, b"\r 50%|#####     | 2.9/5.85 [01:00<01:00, 2.5s/s]\r")
    assert progress.get() == 50
    # 100% в конце не показываем: последний процент выставляет задание.
    feed(progress, b"\r100%|##########| 5.85/5.85 [00:14<00:00, 2.51s/s]\n")
    assert progress.get() == 99


def test_progress_ratio_without_percent():
    progress = stems._Progress()
    feed(progress, b"1.75/7.00 [00:03<00:09]")
    assert progress.get() == 25
    assert "1.75/7.00" in progress.detail()


def test_progress_keeps_split_lines():
    progress = stems._Progress()
    feed(progress, b"Separating track\r")
    progress.feed(b" 10%|#         | 0.6/5.85")
    assert progress.get() == 0
    progress.feed(b" ")
    # Новая порция после перевода строки считает первую строку завершённой.
    progress.feed(b"\n 20%|##        | 1.2/5.85\r")
    assert progress.get() == 20
    assert "20%|##" in progress.detail()


def test_progress_ignores_garbage():
    progress = stems._Progress()
    feed(progress, b"warning: something\n")
    assert progress.get() == 0


def test_safe_stem_removes_windows_forbidden_characters():
    assert stems.safe_stem("C:/music/a<b>c:d?.mp3") == "a_b_c_d_"
    assert stems.safe_stem("  Песня  ") == "Песня"
    assert stems.safe_stem(".mp3") == "track"
    assert stems.safe_stem("") == "track"
    assert len(stems.safe_stem("x" * 200)) == 80


def test_unique_path_never_overwrites(tmp_path):
    parent = tmp_path
    assert Path(stems.unique_path(str(parent), "song_Vocals.wav")) == parent / "song_Vocals.wav"
    (parent / "song_Vocals.wav").write_bytes(b"")
    assert Path(stems.unique_path(str(parent), "song_Vocals.wav")) == parent / "song_Vocals (2).wav"
    (parent / "song_Vocals (2).wav").write_bytes(b"")
    assert Path(stems.unique_path(str(parent), "song_Vocals.wav")) == parent / "song_Vocals (3).wav"


def test_copy_selected_names_files_after_source(tmp_path):
    produced = tmp_path / "produced"
    produced.mkdir()
    for name in stems.STEMS_4:
        (produced / f"{name}.wav").write_bytes(b"wav")
    destination = tmp_path / "out"
    destination.mkdir()

    stems.copy_selected(str(produced), str(destination), "Judas.mp3", ["vocals", "other"])

    assert sorted(p.name for p in destination.iterdir()) == [
        "Judas_Instruments.wav",
        "Judas_Vocals.wav",
    ]
    assert (produced / "drums.wav").is_file(), "невыбранные стемы не трогаем"


def test_copy_selected_reports_missing_stem(tmp_path):
    produced = tmp_path / "produced"
    produced.mkdir()
    destination = tmp_path / "out"
    destination.mkdir()
    with pytest.raises(RuntimeError, match="vocals"):
        stems.copy_selected(str(produced), str(destination), "song.mp3", ["vocals"])


def test_sidecar_rejects_empty_stem_selection():
    from utils import sidecar

    with pytest.raises(ValueError, match="хотя бы один стем"):
        sidecar.stems({"files": ["song.mp3"], "stems": []}, 1, None)


def test_sidecar_rejects_unknown_stem():
    from utils import sidecar

    with pytest.raises(ValueError, match="piano"):
        sidecar.stems({"files": ["song.mp3"], "stems": ["piano"]}, 1, None)


def test_sidecar_accepts_piano_in_six_stem_mode(tmp_path, monkeypatch):
    from utils import sidecar

    checkpoint = tmp_path / "torch" / stems.CHECKPOINT_DIR / stems.CHECKPOINTS[stems.MODEL_6]
    checkpoint.parent.mkdir(parents=True)
    checkpoint.write_bytes(b"th")
    monkeypatch.setattr(stems, "engine_root", lambda: str(tmp_path))
    monkeypatch.setenv("LOCALAPPDATA", str(tmp_path / "local"))

    calls = []
    monkeypatch.setattr(stems, "separate_file", lambda *args: calls.append(args))
    monkeypatch.setattr(sidecar.tempfile, "mkdtemp", lambda **kwargs: str(tmp_path / "job"))
    (tmp_path / "job").mkdir()
    (tmp_path / "song.mp3").write_bytes(b"")

    class Event:
        def is_set(self):
            return False

    result = sidecar.stems(
        {"files": [str(tmp_path / "song.mp3")], "stems": ["piano"], "six_stems": True},
        1,
        Event(),
    )

    assert result["path"] == str(tmp_path / "job")
    assert calls and calls[0][4] == stems.MODEL_6
    assert calls[0][5] == ["piano"]
