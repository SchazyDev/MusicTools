from pathlib import Path

from scripts import prepare_engine_runtime as runtime

ROOT = Path(__file__).resolve().parents[1]


def test_prune_packages_keeps_runtime_and_drops_build_only(tmp_path):
    site = tmp_path / "Lib" / "site-packages"
    torch = site / "torch"
    (torch / "lib").mkdir(parents=True)
    (torch / "include").mkdir()
    (torch / "bin").mkdir()
    (torch / "lib" / "torch_cpu.dll").write_bytes(b"dll")
    (torch / "lib" / "torch_cpu.lib").write_bytes(b"lib")
    (torch / "lib" / "torch_cpu.pdb").write_bytes(b"pdb")
    (torch / "bin" / "protoc.exe").write_bytes(b"exe")
    for name in runtime.PACKAGE_PRUNE_DIRS:
        (site / name).mkdir()
        (site / name / "keep.py").write_text("")

    runtime.prune_packages(tmp_path)
    runtime.prune_packages(tmp_path)

    assert (torch / "lib" / "torch_cpu.dll").exists()
    assert not (torch / "lib" / "torch_cpu.lib").exists()
    assert not (torch / "lib" / "torch_cpu.pdb").exists()
    assert not (torch / "bin" / "protoc.exe").exists()
    assert not (torch / "include").exists()
    for name in runtime.PACKAGE_PRUNE_DIRS:
        assert not (site / name).exists()


def test_installer_hook_removes_files_pruned_from_old_install():
    """NSIS ставит поверх старой папки: обновление должно само убрать обрезки."""
    hook = (ROOT / "src-tauri" / "installer.nsh").read_text(encoding="utf-8")
    site = '$INSTDIR\\resources\\python\\Lib\\site-packages'
    for name in ("include", "share", "test"):
        assert f'RMDir /r "{site}\\torch\\{name}"' in hook
    assert f'Delete "{site}\\torch\\lib\\*.lib"' in hook
    assert f'Delete "{site}\\torch\\lib\\*.pdb"' in hook
    assert f'Delete "{site}\\torch\\bin\\protoc.exe"' in hook
    for name in runtime.PACKAGE_PRUNE_DIRS:
        assert f'RMDir /r "{site}\\{name}"' in hook
