; The one download for Windows: the editor and its tray helper, installed for the current
; user without administrator rights. Build with scripts/build-windows.ps1.
;
; The product is written "blankr."; registry keys and the data folders keep the spelling
; "Blankr", which installed copies and the programs themselves look for.

Unicode true
!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"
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

Name "blankr."
OutFile "${OUTPUT}"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\blankr"
InstallDirRegKey HKCU "${UNINSTALL}" "InstallLocation"
SetCompressor /SOLID lzma
ManifestDPIAware true

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "blankr."
VIAddVersionKey "FileDescription" "blankr. Setup"
VIAddVersionKey "CompanyName" "${PUBLISHER}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "© 2026 ${PUBLISHER}. All rights reserved."

!define MUI_ICON "..\..\assets\windows\Blankr.ico"
!define MUI_UNICON "..\..\assets\windows\Blankr.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\blankr.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Open blankr."

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; A program can stay locked for a moment after it has closed: Windows on Arm holds on to
; one while preparing it for next time. These wait for up to half a minute.
!macro WaitUntilFree FILE
  ${If} ${FileExists} "${FILE}"
    ${For} $R0 1 60
      ClearErrors
      FileOpen $R1 "${FILE}" a
      ${IfNot} ${Errors}
        FileClose $R1
        ${ExitFor}
      ${EndIf}
      Sleep 500
    ${Next}
  ${EndIf}
!macroend

!macro Remove FILE
  ${For} $R0 1 60
    ClearErrors
    Delete "${FILE}"
    ${IfNot} ${Errors}
      ${ExitFor}
    ${EndIf}
    Sleep 500
  ${Next}
!macroend

; Asks a running copy to save and close before its files are replaced or removed.
!macro CloseBlankr
  IfFileExists "$INSTDIR\blankr.exe" 0 +2
    ExecWait '"$INSTDIR\blankr.exe" --quit'
!macroend

!macro Offer EXTENSION
  WriteRegStr HKCU "${CLASSES}\.${EXTENSION}\OpenWithProgids" "Blankr.Document" ""
  WriteRegStr HKCU "${CLASSES}\Applications\blankr.exe\SupportedTypes" ".${EXTENSION}" ""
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

Section "blankr."
  !insertmacro CloseBlankr
  SetOutPath "$INSTDIR"
  !insertmacro WaitUntilFree "$INSTDIR\blankr.exe"
  !insertmacro WaitUntilFree "$INSTDIR\blankrPanel.exe"
  File "/oname=blankr.exe" "${BINARIES}\blankr.exe"
  File "/oname=blankrPanel.exe" "${BINARIES}\blankr-panel.exe"
  File "..\..\THIRD_PARTY_NOTICES.md"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\blankr..lnk" "$INSTDIR\blankr.exe"

  WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "blankr."
  WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL}" "Publisher" "${PUBLISHER}"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\blankr.exe"
  WriteRegStr HKCU "${UNINSTALL}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "${UNINSTALL}" "EstimatedSize" $0

  WriteRegStr HKCU "${CLASSES}\Blankr.Document" "" "blankr. document"
  WriteRegStr HKCU "${CLASSES}\Blankr.Document\DefaultIcon" "" "$INSTDIR\blankr.exe,0"
  WriteRegStr HKCU "${CLASSES}\Blankr.Document\shell\open\command" "" '"$INSTDIR\blankr.exe" "%1"'
  WriteRegStr HKCU "${CLASSES}\Applications\blankr.exe" "FriendlyAppName" "blankr."
  WriteRegStr HKCU "${CLASSES}\Applications\blankr.exe\shell\open\command" "" '"$INSTDIR\blankr.exe" "%1"'
  !insertmacro EachFileType Offer
  !insertmacro RefreshShell

  ; Brings the tray helper back after an update. It leaves at once if it is switched off.
  Exec '"$INSTDIR\blankrPanel.exe" --login'
SectionEnd

; Removes the program. Notes, history and settings in %APPDATA%\Blankr are kept.
Section "Uninstall"
  !insertmacro CloseBlankr
  !insertmacro Remove "$INSTDIR\blankr.exe"
  !insertmacro Remove "$INSTDIR\blankrPanel.exe"
  Delete "$INSTDIR\THIRD_PARTY_NOTICES.md"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\blankr..lnk"
  DeleteRegValue HKCU "${RUN}" "Blankr"
  DeleteRegValue HKCU "${APPROVED}" "Blankr"
  DeleteRegKey HKCU "${UNINSTALL}"
  DeleteRegKey HKCU "${CLASSES}\Blankr.Document"
  DeleteRegKey HKCU "${CLASSES}\Applications\blankr.exe"
  !insertmacro EachFileType Withdraw
  !insertmacro RefreshShell
  ; The Markdown preview's cache.
  RMDir /r "$LOCALAPPDATA\Blankr\WebView2"
  RMDir "$LOCALAPPDATA\Blankr"
SectionEnd
