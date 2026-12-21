; Installer hooks for the Tauri build (see bundle.windows.nsis.installerHooks).
;
; LinguaReader 1.4.x and older were Electron apps, installed by electron-builder
; under its own uninstall key (a UUID v5 of the app id "com.linguareader.app").
; Before installing, remove that old copy so there is one LinguaReader in the
; Start menu. Its data (%APPDATA%\LinguaReader) stays: the Tauri app uses the
; same folder, so words, lists and settings carry over.

!define LR_ELECTRON_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\4273beb6-e901-510d-819b-4474b0049066"

!macro LR_REMOVE_ELECTRON ROOT
  ReadRegStr $R0 ${ROOT} "${LR_ELECTRON_KEY}" "QuietUninstallString"
  ${If} $R0 != ""
    DetailPrint "Removing the previous version of LinguaReader"
    ExecWait '$R0'
    ; The uninstaller copies itself to a temp folder and returns at once: wait for it
    StrCpy $R1 0
    ${Do}
      ReadRegStr $R0 ${ROOT} "${LR_ELECTRON_KEY}" "QuietUninstallString"
      ${If} $R0 == ""
      ${OrIf} $R1 >= 60
        ${Break}
      ${EndIf}
      Sleep 500
      IntOp $R1 $R1 + 1
    ${Loop}
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro LR_REMOVE_ELECTRON HKCU
  !insertmacro LR_REMOVE_ELECTRON HKLM
!macroend

; Builds before text recognition became a download shipped its models and
; ONNX Runtime next to the app (about 126 MB). They are not used any more.
!macro NSIS_HOOK_POSTINSTALL
  RMDir /r "$INSTDIR\ocr"
  RMDir /r "$INSTDIR\ort"
!macroend
