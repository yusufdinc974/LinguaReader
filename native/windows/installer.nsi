; Installer for the native (no web view) build of LinguaReader.
;
;   makensis -DVERSION=1.4.3 -DEXE=path\linguareader.exe -DPDFIUM=path\pdfium.dll \
;            -DOUT=LinguaReader-Native-Setup-1.4.3.exe native/windows/installer.nsi
;
; Per-user install (no admin prompt) into %LOCALAPPDATA%\Programs. It is named
; "LinguaReader Native" so it can sit next to the regular build while it is a
; preview; both use the same data folder (%APPDATA%\LinguaReader), so words,
; lists, books and downloaded voices, dictionaries and OCR models are shared.

Unicode true
SetCompressor /SOLID lzma
RequestExecutionLevel user

!include "MUI2.nsh"

!ifndef VERSION
  !define VERSION "0.0.0"
!endif
!define NAME "LinguaReader Native"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\LinguaReaderNative"

Name "${NAME}"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\LinguaReader Native"
InstallDirRegKey HKCU "${UNINST_KEY}" "InstallLocation"
BrandingText "LinguaReader ${VERSION}"

!define MUI_ICON "..\..\src-tauri\icons\icon.ico"
!define MUI_UNICON "..\..\src-tauri\icons\icon.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\LinguaReader.exe"

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"

Section "Install"
  ; An update runs this installer while the app is closing: give it a moment
  Sleep 800
  SetOutPath "$INSTDIR"
  File "/oname=LinguaReader.exe" "${EXE}"
  File "${PDFIUM}"
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\LinguaReader.exe"

  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${NAME}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "LinguaReader"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\LinguaReader.exe"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\LinguaReader.exe"
  Delete "$INSTDIR\pdfium.dll"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${NAME}.lnk"
  DeleteRegKey HKCU "${UNINST_KEY}"
  ; The data folder (%APPDATA%\LinguaReader) is kept: other builds use it too.
SectionEnd
