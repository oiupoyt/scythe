!include "FileFunc.nsh"
!include "LogicLib.nsh"

Name "Scythe"
OutFile "..\..\dist\scythe.exe"
Caption "Scythe Screen Recorder"
Icon "..\..\assets\logo\scythe.ico"
SilentInstall silent
RequestExecutionLevel user

Section
  ; Terminate any running instances so locked executables and DLLs can be updated cleanly.
  ; This launcher is downloaded and run as scythe.exe, the same image name as the
  ; program it unpacks, so it is excluded by PID or it would terminate itself here.
  System::Call 'kernel32::GetCurrentProcessId() i .r0'
  nsExec::Exec 'taskkill /F /FI "PID ne $0" /IM scythe.exe /T'
  nsExec::Exec 'taskkill /F /IM scythe-ui.exe /T'
  nsExec::Exec 'taskkill /F /IM scythe-daemon.exe /T'
  nsExec::Exec 'taskkill /F /IM vrec-ui.exe /T'
  nsExec::Exec 'taskkill /F /IM vrec-daemon.exe /T'
  nsExec::Exec 'powershell -NoProfile -NonInteractive -WindowStyle Hidden -Command "Get-Process -Name scythe, scythe-ui, scythe-daemon, vrec-ui, vrec-daemon -ErrorAction SilentlyContinue | Where-Object { $$_.Id -ne $0 } | Stop-Process -Force"'
  Sleep 1500

  SetOverwrite try
  ; Extract self-contained binaries and all runtime DLLs directly to user app data
  SetOutPath "$LOCALAPPDATA\scythe"
  File /r "..\..\dist\bundle\*.*"

  ; Execute scythe with any forwarded command-line arguments, or default to overlay menu
  ${GetParameters} $R0
  ${If} $R0 == ""
    Exec '"$LOCALAPPDATA\scythe\scythe.exe" --menu'
  ${Else}
    Exec '"$LOCALAPPDATA\scythe\scythe.exe" $R0'
  ${EndIf}
SectionEnd
