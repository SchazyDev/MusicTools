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
    (profile / stems.CHECKPOINT_DIR / "955717e8-8726e21a.th").write_bytes(b"")
    monkeypatch.setattr(stems, "engine_root", lambda: str(tmp_path / "resources"))
    monkeypatch.setenv("LOCALAPPDATA", str(local))
    return resources, profile


def test_model_found_in_profile_when_resources_empty(torch_homes):
    _resources, profile = torch_homes
    assert stems.has_model()
    assert Path(stems.torch_home()) == profile


def test_no_model_without_checkpoint(tmp_path, monkeypatch):
    resources = tmp_path / "resources" / "torch"
    resources.mkdir(parents=True)
    monkeypatch.setattr(stems, "engine_root", lambda: str(tmp_path / "resources"))
    monkeypatch.setenv("LOCALAPPDATA", str(tmp_path / "local"))
    assert not stems.has_model()
    assert Path(stems.torch_home()) == resources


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


def test_unique_dir_never_overwrites(tmp_path):
    parent = tmp_path
    assert Path(stems.unique_dir(str(parent), "song")) == parent / "song"
    (parent / "song").mkdir()
    assert Path(stems.unique_dir(str(parent), "song")) == parent / "song (2)"
    (parent / "song (2)").mkdir()
    assert Path(stems.unique_dir(str(parent), "song")) == parent / "song (3)"


def test_copy_selected_keeps_only_requested_stems(tmp_path):
    produced = tmp_path / "produced"
    produced.mkdir()
    for name in stems.STEMS:
        (produced / f"{name}.wav").write_bytes(b"wav")
    target = tmp_path / "song"

    stems.copy_selected(str(produced), str(target), ["vocals", "bass"])

    assert sorted(p.name for p in target.iterdir()) == ["bass.wav", "vocals.wav"]
    assert (produced / "drums.wav").is_file(), "невыбранные стемы не трогаем"


def test_copy_selected_reports_missing_stem(tmp_path):
    produced = tmp_path / "produced"
    produced.mkdir()
    with pytest.raises(RuntimeError, match="vocals"):
        stems.copy_selected(str(produced), str(tmp_path / "song"), ["vocals"])


def test_sidecar_rejects_empty_stem_selection():
    from utils import sidecar

    with pytest.raises(ValueError, match="хотя бы один стем"):
        sidecar.stems({"files": ["song.mp3"], "stems": []}, 1, None)


def test_sidecar_rejects_unknown_stem():
    from utils import sidecar

    with pytest.raises(ValueError, match="piano"):
        sidecar.stems({"files": ["song.mp3"], "stems": ["piano"]}, 1, None)
