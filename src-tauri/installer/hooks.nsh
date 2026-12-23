; Added to the installer Tauri builds (tauri.conf.json, bundle.windows.nsis.installerHooks).

; The optional Windows service (src-tauri/src/service) lies in Program Files and has to
; go together with the program. Removing it needs an administrator, so Windows asks.
; An update leaves it alone.
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    ReadRegStr $R9 HKLM "SYSTEM\CurrentControlSet\Services\TezConnectService" "ImagePath"
    ${If} $R9 != ""
      ExecShellWait "runas" "$INSTDIR\${MAINBINARYNAME}.exe" "--service-remove" SW_HIDE
    ${EndIf}
  ${EndIf}
!macroend
