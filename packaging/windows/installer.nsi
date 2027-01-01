; Installateur NSIS d'AirCast (Windows x64).
; Définitions attendues : ROOT, VERSION, OUTFILE.
Unicode true
!include "MUI2.nsh"
!include "FileFunc.nsh"

!ifndef ROOT
  !define ROOT "."
!endif
!ifndef VERSION
  !define VERSION "1.4.4"
!endif
!ifndef OUTFILE
  !define OUTFILE "${ROOT}/dist/AirCast-${VERSION}-Windows-x64-Setup.exe"
!endif

!define APP_NAME "AirCast"
!define APP_PUBLISHER "Becklig"
!define APP_EXE "aircast-pc.exe"
!define APP_ID "AirCastPC"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}"

Name "${APP_NAME} ${VERSION}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\${APP_NAME}"
InstallDirRegKey HKCU "Software\${APP_ID}" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma
BrandingText "AirCast - Partage d'écran local"

!define MUI_ICON "${ROOT}/assets/icon.ico"
!define MUI_UNICON "${ROOT}/assets/icon.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Lancer ${APP_NAME}"
!define MUI_WELCOMEPAGE_TITLE "Bienvenue dans l'installation d'${APP_NAME}"
!define MUI_WELCOMEPAGE_TEXT "Cet assistant va installer ${APP_NAME} ${VERSION} sur votre ordinateur.$\r$\n$\r$\n${APP_NAME} permet de partager l'écran de ce PC vers un autre PC du même réseau local, ou de regarder l'écran d'un autre PC.$\r$\n$\r$\nCliquez sur Suivant pour continuer."

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "French"

Section "AirCast" SecMain
  SetOutPath "$INSTDIR"
  File "${ROOT}/target/x86_64-pc-windows-gnu/release/aircast-pc.exe"
  File "/oname=LISEZMOI.txt" "${ROOT}/packaging/windows/LISEZMOI.txt"
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; Supprime les raccourcis créés par les versions <= 1.4.3 (ancien nom affiché).
  Delete "$SMPROGRAMS\AirCast PC\AirCast PC.lnk"
  Delete "$SMPROGRAMS\AirCast PC\Désinstaller AirCast PC.lnk"
  RMDir "$SMPROGRAMS\AirCast PC"
  Delete "$DESKTOP\AirCast PC.lnk"

  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\Désinstaller ${APP_NAME}.lnk" "$INSTDIR\Uninstall.exe"
  CreateShortcut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0

  WriteRegStr HKCU "Software\${APP_ID}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE}"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "URLInfoAbout" "https://github.com/Becklig/aircast-pc"
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${UNINST_KEY}" "EstimatedSize" "$0"
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\LISEZMOI.txt"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\Désinstaller ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"
  Delete "$DESKTOP\${APP_NAME}.lnk"

  DeleteRegKey HKCU "${UNINST_KEY}"
  DeleteRegKey HKCU "Software\${APP_ID}"
SectionEnd
