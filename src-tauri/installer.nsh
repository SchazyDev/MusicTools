; NSIS installs over the old directory and never deletes files that the new
; version does not ship, so an upgrade from 2.6.0 would keep ~900 MB of
; build-only engine files. Keep this list in sync with prune_packages() in
; scripts/prepare_engine_runtime.py; tests/test_engine_runtime.py checks it.
;
; MSI does not need this: its major upgrade uninstalls the old product first.
!macro NSIS_HOOK_POSTINSTALL
  RMDir /r "$INSTDIR\resources\python\Lib\site-packages\sympy"
  RMDir /r "$INSTDIR\resources\python\Lib\site-packages\networkx"
  RMDir /r "$INSTDIR\resources\python\Lib\site-packages\mpmath"
  RMDir /r "$INSTDIR\resources\python\Lib\site-packages\pip"
  RMDir /r "$INSTDIR\resources\python\Lib\site-packages\torch\include"
  RMDir /r "$INSTDIR\resources\python\Lib\site-packages\torch\share"
  RMDir /r "$INSTDIR\resources\python\Lib\site-packages\torch\test"
  Delete "$INSTDIR\resources\python\Lib\site-packages\torch\lib\*.lib"
  Delete "$INSTDIR\resources\python\Lib\site-packages\torch\lib\*.pdb"
  Delete "$INSTDIR\resources\python\Lib\site-packages\torch\bin\protoc.exe"
!macroend
