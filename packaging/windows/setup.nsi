Unicode true
!include "MUI2.nsh"
!include "x64.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Margatroid"
!define WEBVIEW "Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
Name "Margatroid Nightly"

!ifdef TEST_ONLY
  OutFile "Fixture.exe"
  RequestExecutionLevel user
  SilentInstall silent
  SilentUnInstall silent
!else
  OutFile "Margatroid-Installer.exe"
  RequestExecutionLevel admin
!endif
InstallDir "$PROGRAMFILES64\Margatroid"
SetCompressor /SOLID lzma
VIProductVersion "0.0.0.0"
VIAddVersionKey "ProductVersion" "Nightly"
VIAddVersionKey "ProductName" "Margatroid"
VIAddVersionKey "FileDescription" "Margatroid Setup"
VIAddVersionKey "FileVersion" "Nightly"
VIAddVersionKey "LegalCopyright" "Margatroid contributors"
!define MUI_ICON "icon.ico"
!define MUI_UNICON "icon.ico"
!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "payload\LICENSE"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"

LangString BadDir ${LANG_ENGLISH} "Choose an empty application folder. To upgrade, keep the original location."
LangString BadDir ${LANG_SIMPCHINESE} "请选择空的应用目录。升级时请保留原安装位置。"
LangString NeedWebview ${LANG_ENGLISH} "Install Microsoft Edge WebView2 Runtime before installing Margatroid."
LangString NeedWebview ${LANG_SIMPCHINESE} "请先安装 Microsoft Edge WebView2 Runtime。"
LangString InUse ${LANG_ENGLISH} "Close Margatroid and its server before continuing."
LangString InUse ${LANG_SIMPCHINESE} "请先从托盘退出 Margatroid 并关闭独立服务。"
Var Previous

!macro CheckFile NAME
  ${If} ${FileExists} "$INSTDIR\${NAME}"
    System::Call 'kernel32::CreateFileW(w "$INSTDIR\${NAME}", i 0x40000000, i 7, p 0, i 3, i 0, p 0) p.r0'
    ${If} $0 == -1
      MessageBox MB_ICONSTOP "$(InUse)" /SD IDOK
      Abort
    ${EndIf}
    System::Call 'kernel32::CloseHandle(p r0)'
  ${EndIf}
!macroend

!macro CheckRunning
  !insertmacro CheckFile "margatroid.exe"
  !insertmacro CheckFile "bin\margatroid-server.exe"
  !insertmacro CheckFile "bin\tool_runner.exe"
  !insertmacro CheckFile "bin\shell-client.exe"
  !insertmacro CheckFile "bin\wxc-exec.exe"
  !insertmacro CheckFile "tools\margatroid\mcp-register\dev\bin\mcp-client.exe"
!macroend

Function .onInit
  ${IfNot} ${IsNativeAMD64}
    MessageBox MB_ICONSTOP 'Margatroid requires Windows x64.' /SD IDOK
    Abort
  ${EndIf}
  SetRegView 32
  ReadRegStr $0 HKLM "${WEBVIEW}" "pv"
  ${If} $0 == ""
  ${OrIf} $0 == "0.0.0.0"
    MessageBox MB_ICONSTOP "$(NeedWebview)" /SD IDOK
    Abort
  ${EndIf}
  SetRegView 64
!ifdef TEST_ONLY
  ReadEnvStr $INSTDIR "MARGATROID_FIXTURE"
  StrCmp $INSTDIR "" 0 +2
    Abort
  IfFileExists "$INSTDIR\Uninstall.exe" 0 +2
    StrCpy $Previous $INSTDIR
!else
  ReadRegStr $Previous HKLM "${KEY}" "InstallLocation"
!endif
  ${If} $Previous != ""
    StrCpy $INSTDIR $Previous
  ${EndIf}
FunctionEnd

Section "Margatroid"
  SetShellVarContext all
  SetRegView 64
  ${GetRoot} "$INSTDIR" $0
  ${If} $INSTDIR == "$0\"
  ${OrIf} $INSTDIR == "$0"
  ${OrIf} $INSTDIR == "$PROGRAMFILES64"
    Goto BadDirectory
  ${EndIf}
  ${If} $Previous != ""
    ${If} $INSTDIR != $Previous
      Goto BadDirectory
    ${EndIf}
  ${Else}
    FindFirst $1 $2 "$INSTDIR\*.*"
    ${DoWhile} $2 != ""
      ${If} $2 != "."
      ${AndIf} $2 != ".."
        FindClose $1
        Goto BadDirectory
      ${EndIf}
      FindNext $1 $2
    ${Loop}
    FindClose $1
  ${EndIf}
  !insertmacro CheckRunning
  !include "install.nsh"
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
!ifndef TEST_ONLY
  WriteRegStr HKLM "${KEY}" "DisplayName" "Margatroid Nightly"
  WriteRegStr HKLM "${KEY}" "DisplayVersion" "Nightly"
  WriteRegStr HKLM "${KEY}" "DisplayIcon" "$INSTDIR\margatroid.exe"
  WriteRegStr HKLM "${KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD HKLM "${KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${KEY}" "NoRepair" 1
  CreateShortcut "$SMPROGRAMS\Margatroid.lnk" "$INSTDIR\margatroid.exe"
  CreateShortcut "$DESKTOP\Margatroid.lnk" "$INSTDIR\margatroid.exe"
!endif
  Goto Complete
BadDirectory:
  MessageBox MB_ICONSTOP "$(BadDir)" /SD IDOK
  Abort
Complete:
SectionEnd

Section "Uninstall"
  SetShellVarContext all
  SetRegView 64
!ifndef TEST_ONLY
  ReadRegStr $0 HKLM "${KEY}" "InstallLocation"
  ${If} $0 != $INSTDIR
    Abort
  ${EndIf}
!endif
  !insertmacro CheckRunning
  !include "uninstall.nsh"
!ifndef TEST_ONLY
  Delete "$SMPROGRAMS\Margatroid.lnk"
  Delete "$DESKTOP\Margatroid.lnk"
  DeleteRegKey HKLM "${KEY}"
!endif
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
