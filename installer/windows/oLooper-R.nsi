Unicode true
RequestExecutionLevel user
!include "MUI2.nsh"

!ifndef APP_VERSION
  !error "APP_VERSION is required"
!endif
!ifndef APP_STAGE
  !error "APP_STAGE is required"
!endif
!ifndef OUTPUT_FILE
  !error "OUTPUT_FILE is required"
!endif
!ifndef APP_ICON
  !error "APP_ICON is required"
!endif

Name "oLooper-R ${APP_VERSION}"
OutFile "${OUTPUT_FILE}"
Icon "${APP_ICON}"
UninstallIcon "${APP_ICON}"
InstallDir "$LOCALAPPDATA\Programs\oLooper-R"
InstallDirRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\oLooper-R" "InstallLocation"

!define MUI_ABORTWARNING
!define MUI_ICON "${APP_ICON}"
!define MUI_UNICON "${APP_ICON}"
!define MUI_WELCOMEFINISHPAGE_BITMAP "${__FILEDIR__}\welcome.bmp"
!define MUI_HEADER_TRANSPARENT_TEXT
BrandingText "oLooper-R  |  Windows"
!define MUI_WELCOMEPAGE_TITLE "Bienvenido a oLooper-R"
!define MUI_WELCOMEPAGE_TEXT "Este asistente instalara oLooper-R ${APP_VERSION} para tu usuario.$\r$\n$\r$\nPodras elegir la carpeta de instalacion y si deseas crear un acceso directo en el escritorio.$\r$\n$\r$\nLa aplicacion es experimental y no esta firmada."
!define MUI_FINISHPAGE_TITLE "oLooper-R esta listo"
!define MUI_FINISHPAGE_TEXT "La instalacion ha finalizado. Tablist requiere Microsoft Edge WebView2 Runtime."
!define MUI_FINISHPAGE_RUN "$INSTDIR\oLooper-R.exe"
!define MUI_FINISHPAGE_RUN_NOTCHECKED
!define MUI_FINISHPAGE_RUN_TEXT "Abrir oLooper-R"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Spanish"

Section "oLooper-R (necesario)"
  SectionIn RO
  SetOutPath "$INSTDIR"
  File "${APP_STAGE}\oLooper-R.exe"
  File "${APP_STAGE}\oLooper-Tablist.exe"
  File "${APP_STAGE}\app.ico"
  File "${APP_STAGE}\LICENSE"
  File "${APP_STAGE}\SLINT-LICENSE.md"
  File "${APP_STAGE}\INSTALL.txt"

  CreateDirectory "$SMPROGRAMS\oLooper-R"
  CreateShortCut "$SMPROGRAMS\oLooper-R\oLooper-R.lnk" "$INSTDIR\oLooper-R.exe" "" "$INSTDIR\app.ico"
  CreateShortCut "$SMPROGRAMS\oLooper-R\Desinstalar oLooper-R.lnk" "$INSTDIR\Uninstall.exe"

  WriteUninstaller "$INSTDIR\Uninstall.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\oLooper-R" "DisplayName" "oLooper-R"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\oLooper-R" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\oLooper-R" "Publisher" "oLooper-R"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\oLooper-R" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\oLooper-R" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\oLooper-R" "DisplayIcon" "$INSTDIR\app.ico"
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\oLooper-R" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\oLooper-R" "NoRepair" 1
SectionEnd

Section "Crear acceso directo en el escritorio"
  IfFileExists "$DESKTOP\oLooper-R.lnk" desktop_done
  CreateShortCut "$DESKTOP\oLooper-R.lnk" "$INSTDIR\oLooper-R.exe" "" "$INSTDIR\app.ico"
  IfErrors desktop_done
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\oLooper-R" "DesktopShortcut" 1
  desktop_done:
SectionEnd

Section "Uninstall"
  Delete "$SMPROGRAMS\oLooper-R\oLooper-R.lnk"
  Delete "$SMPROGRAMS\oLooper-R\Desinstalar oLooper-R.lnk"
  ReadRegDWORD $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\oLooper-R" "DesktopShortcut"
  IntCmp $0 1 0 desktop_skip desktop_skip
  Delete "$DESKTOP\oLooper-R.lnk"
  desktop_skip:
  RMDir "$SMPROGRAMS\oLooper-R"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\oLooper-R"

  Delete "$INSTDIR\oLooper-R.exe"
  Delete "$INSTDIR\oLooper-Tablist.exe"
  Delete "$INSTDIR\app.ico"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\SLINT-LICENSE.md"
  Delete "$INSTDIR\INSTALL.txt"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
