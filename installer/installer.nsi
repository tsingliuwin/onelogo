; NSIS installer for OneLogo (Windows).
;
; Built in CI (release.yml) with:
;   makensis /DVERSION=<x.y.z> /DTAG=<vX.Y.Z> /DEXEPATH=<path\to\onelogo.exe> installer/installer.nsi
;
; Design decisions:
;   - Per-user install ($LOCALAPPDATA\Programs\OneLogo), no UAC prompt:
;     matches VS Code's model and lets the in-app auto-updater replace the
;     exe in place without admin rights (see src/updater.rs).

!ifndef VERSION
  !define VERSION "0.0.0"
!endif
!ifndef TAG
  !define TAG "vdev"
!endif
!ifndef EXEPATH
  !define EXEPATH "onelogo.exe"
!endif
; 图标：CI 用 /DICONPATH 传仓库根的绝对路径（makensis 默认把工作目录切到本脚本
; 所在的 installer/，相对路径 assets/... 会找不到）；本地默认相对脚本回上级。
!ifndef ICONPATH
  !define ICONPATH "..\assets\icon.ico"
!endif

!define APPNAME "OneLogo"
!define EXE     "onelogo.exe"
!define UNINSTKEY "OneLogo"
!define UNINSTREG "Software\Microsoft\Windows\CurrentVersion\Uninstall\${UNINSTKEY}"

Name "${APPNAME} ${VERSION}"
!ifndef OUTFILE
  !define OUTFILE "onelogo-${TAG}-win-x64-setup.exe"
!endif
OutFile "${OUTFILE}"
; 安装器图标
Icon "${ICONPATH}"

; Per-user install: no admin elevation, writable by the user (auto-updater
; needs write access to the install directory).
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\${APPNAME}"
InstallDirRegKey HKCU "${UNINSTREG}" "InstallLocation"

; Simple two-page flow: pick folder, then install.
Page directory
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Section "Install"
  SetOutPath "$INSTDIR"
  File "/oname=${EXE}" "${EXEPATH}"

  ; Start-menu folder + shortcuts.
  CreateDirectory "$SMPROGRAMS\${APPNAME}"
  CreateShortcut "$SMPROGRAMS\${APPNAME}\${APPNAME}.lnk" "$INSTDIR\${EXE}"
  CreateShortcut "$SMPROGRAMS\${APPNAME}\Uninstall ${APPNAME}.lnk" "$INSTDIR\uninstall.exe"
  ; Desktop shortcut for quick access.
  CreateShortcut "$DESKTOP\${APPNAME}.lnk" "$INSTDIR\${EXE}"

  ; Uninstaller + Add/Remove Programs entry (per-user = HKCU).
  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "${UNINSTREG}" "DisplayName"     "${APPNAME}"
  WriteRegStr HKCU "${UNINSTREG}" "DisplayVersion"  "${VERSION}"
  WriteRegStr HKCU "${UNINSTREG}" "DisplayIcon"     "$INSTDIR\${EXE}"
  WriteRegStr HKCU "${UNINSTREG}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTREG}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTREG}" "Publisher"       "OneLogo"
  WriteRegDWORD HKCU "${UNINSTREG}" "EstimatedSize" 0x5000
SectionEnd

Section "Uninstall"
  ; Kill a running instance so the exe isn't locked (best-effort).
  nsExec::ExecToLog 'taskkill /IM "${EXE}" /F'
  Sleep 500

  Delete "$INSTDIR\${EXE}"
  Delete "$INSTDIR\${EXE}.old"     ; leftover from an in-place auto-update
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\${APPNAME}\${APPNAME}.lnk"
  Delete "$SMPROGRAMS\${APPNAME}\Uninstall ${APPNAME}.lnk"
  RMDir "$SMPROGRAMS\${APPNAME}"
  Delete "$DESKTOP\${APPNAME}.lnk"

  DeleteRegKey HKCU "${UNINSTREG}"
SectionEnd
