Unicode true
!include "LogicLib.nsh"
RequestExecutionLevel user
SilentInstall silent
AutoCloseWindow true
ShowInstDetails nevershow

!ifndef APP_STAGE
  !error "APP_STAGE is required"
!endif
!ifndef OUTPUT_FILE
  !error "OUTPUT_FILE is required"
!endif
!ifndef APP_ICON
  !error "APP_ICON is required"
!endif

Name "oLooper-R Portable"
OutFile "${OUTPUT_FILE}"
Icon "${APP_ICON}"

Section
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File "${APP_STAGE}\oLooper-R.exe"
  File "${APP_STAGE}\oLooper-Tablist.exe"
  File "${APP_STAGE}\LICENSE"
  File "${APP_STAGE}\SLINT-LICENSE.md"
  ; The main application uses this only to mark freshly created libraries as
  ; portable. Existing selected libraries are never adopted or modified.
  System::Call 'Kernel32::SetEnvironmentVariableW(w "OLOOPER_SINGLE_FILE", w "1") i .r1'
  ${If} $1 == 0
    Goto launch_failed
  ${EndIf}
  ClearErrors
  ExecWait '"$PLUGINSDIR\oLooper-R.exe"' $0
  IfErrors launch_failed
  SetOutPath "$TEMP"
  Delete "$PLUGINSDIR\oLooper-R.exe"
  Delete "$PLUGINSDIR\oLooper-Tablist.exe"
  Delete "$PLUGINSDIR\LICENSE"
  Delete "$PLUGINSDIR\SLINT-LICENSE.md"
  SetErrorLevel $0
  Goto done
  launch_failed:
    SetOutPath "$TEMP"
    Delete "$PLUGINSDIR\oLooper-R.exe"
    Delete "$PLUGINSDIR\oLooper-Tablist.exe"
    Delete "$PLUGINSDIR\LICENSE"
    Delete "$PLUGINSDIR\SLINT-LICENSE.md"
    MessageBox MB_ICONSTOP "No se pudo iniciar oLooper-R."
    SetErrorLevel 1
  done:
SectionEnd
