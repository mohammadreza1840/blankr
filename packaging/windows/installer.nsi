; The one download for Windows: the editor and its tray helper, installed for the current
; user without administrator rights. Build with scripts/build-windows.ps1.

Unicode true
!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "file-types.nsh"

!ifndef VERSION
  !error "Pass /DVERSION=x.y.z"
!endif
!ifndef BINARIES
  !error "Pass /DBINARIES=<folder holding blankr.exe and blankr-panel.exe>"
!endif
!ifndef OUTPUT
  !error "Pass /DOUTPUT=<installer to write>"
!endif

!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\Blankr"
!define RUN "Software\Microsoft\Windows\CurrentVersion\Run"
!define APPROVED "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"
!define CLASSES "Software\Classes"
!define PUBLISHER "novusian"

Name "Blankr."
OutFile "${OUTPUT}"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\Blankr"
InstallDirRegKey HKCU "${UNINSTALL}" "InstallLocation"
SetCompressor /SOLID lzma
ManifestDPIAware true

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Blankr."
VIAddVersionKey "FileDescription" "Blankr. Setup"
VIAddVersionKey "CompanyName" "${PUBLISHER}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "© 2026 ${PUBLISHER}. All rights reserved."

!define MUI_ICON "..\..\assets\windows\Blankr.ico"
!define MUI_UNICON "..\..\assets\windows\Blankr.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\Blankr.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Open Blankr."

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Asks a running copy to save and close before its files are replaced or removed.
!macro CloseBlankr
  IfFileExists "$INSTDIR\Blankr.exe" 0 +2
    ExecWait '"$INSTDIR\Blankr.exe" --quit'
!macroend

!macro Offer EXTENSION
  WriteRegStr HKCU "${CLASSES}\.${EXTENSION}\OpenWithProgids" "Blankr.Document" ""
  WriteRegStr HKCU "${CLASSES}\Applications\Blankr.exe\SupportedTypes" ".${EXTENSION}" ""
!macroend

!macro Withdraw EXTENSION
  DeleteRegValue HKCU "${CLASSES}\.${EXTENSION}\OpenWithProgids" "Blankr.Document"
  DeleteRegKey /ifempty HKCU "${CLASSES}\.${EXTENSION}\OpenWithProgids"
  DeleteRegKey /ifempty HKCU "${CLASSES}\.${EXTENSION}"
!macroend

!macro RefreshShell
  ; Tells Explorer that "Open with" changed.
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend

Section "Blankr."
  !insertmacro CloseBlankr
  SetOutPath "$INSTDIR"
  File "/oname=Blankr.exe" "${BINARIES}\blankr.exe"
  File "/oname=BlankrPanel.exe" "${BINARIES}\blankr-panel.exe"
  File "..\..\THIRD_PARTY_NOTICES.md"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Blankr.lnk" "$INSTDIR\Blankr.exe"

  WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "Blankr."
  WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL}" "Publisher" "${PUBLISHER}"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\Blankr.exe"
  WriteRegStr HKCU "${UNINSTALL}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "${UNINSTALL}" "EstimatedSize" $0

  WriteRegStr HKCU "${CLASSES}\Blankr.Document" "" "Blankr. document"
  WriteRegStr HKCU "${CLASSES}\Blankr.Document\DefaultIcon" "" "$INSTDIR\Blankr.exe,0"
  WriteRegStr HKCU "${CLASSES}\Blankr.Document\shell\open\command" "" '"$INSTDIR\Blankr.exe" "%1"'
  WriteRegStr HKCU "${CLASSES}\Applications\Blankr.exe" "FriendlyAppName" "Blankr."
  WriteRegStr HKCU "${CLASSES}\Applications\Blankr.exe\shell\open\command" "" '"$INSTDIR\Blankr.exe" "%1"'
  !insertmacro EachFileType Offer
  !insertmacro RefreshShell

  ; Brings the tray helper back after an update. It leaves at once if it is switched off.
  Exec '"$INSTDIR\BlankrPanel.exe" --login'
SectionEnd

; Removes the program. Notes, history and settings in %APPDATA%\Blankr are kept.
Section "Uninstall"
  !insertmacro CloseBlankr
  Delete "$INSTDIR\Blankr.exe"
  Delete "$INSTDIR\BlankrPanel.exe"
  Delete "$INSTDIR\THIRD_PARTY_NOTICES.md"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Blankr.lnk"
  DeleteRegValue HKCU "${RUN}" "Blankr"
  DeleteRegValue HKCU "${APPROVED}" "Blankr"
  DeleteRegKey HKCU "${UNINSTALL}"
  DeleteRegKey HKCU "${CLASSES}\Blankr.Document"
  DeleteRegKey HKCU "${CLASSES}\Applications\Blankr.exe"
  !insertmacro EachFileType Withdraw
  !insertmacro RefreshShell
  ; The Markdown preview's cache.
  RMDir /r "$LOCALAPPDATA\Blankr\WebView2"
  RMDir "$LOCALAPPDATA\Blankr"
SectionEnd
