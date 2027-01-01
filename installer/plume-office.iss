; Plume Office 标准 Inno Setup 6 全中文现代化安装脚本（供 CI 或本机 Inno Setup 环境编译）

#define MyAppName "Plume Office"
#define MyAppVersion "0.1.0"
#define MyAppPublisher "Plume Office"
#define MyAppExeName "PlumeOffice.exe"

[Setup]
AppId={{8D6E4A25-5B91-49B3-A1C8-72D9A1E01105}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
DisableWelcomePage=no
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog
OutputDir=..\dist
OutputBaseFilename=PlumeOffice-InnoSetup-{#MyAppVersion}-x64
SetupIconFile=..\assets\brand\plume-office.ico
UninstallDisplayIcon={app}\plume-office.ico
UninstallDisplayName={#MyAppName}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
WizardSizePercent=115,115
WizardResizable=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
ChangesAssociations=yes

[Languages]
Name: "chinesesimplified"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"

[Messages]
SetupWindowTitle={#MyAppName} {#MyAppVersion} 安装向导
WelcomeLabel1=欢迎安装 {#MyAppName}
WelcomeLabel2=Plume Office 是一款纯 Rust 打造的 Windows 原生高性能办公套件，单窗口支持电子表格（.xlsx）与文字文档（.docx），极速启动、零广告、纯本地运行。%n%n点击「下一步」即可开始安装。
FinishedHeadingLabel={#MyAppName} 安装完成
FinishedLabel=Plume Office 已成功安装到您的计算机，您可以立即启动体验原生高速办公。

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式（推荐）"; GroupDescription: "快捷方式选项:"
Name: "assoc_xlsx"; Description: "将 .xlsx 电子表格关联到 Plume Office"; GroupDescription: "文件类型关联:"
Name: "assoc_docx"; Description: "将 .docx 文字文档关联到 Plume Office"; GroupDescription: "文件类型关联:"

[Files]
Source: "..\target\release\plume-app.exe"; DestDir: "{app}"; DestName: "{#MyAppExeName}"; Flags: ignoreversion
Source: "..\assets\brand\plume-office.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\brand\plume-sheet-doc.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\brand\plume-word-doc.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\docs\requirements.md"; DestDir: "{app}"; DestName: "使用说明.md"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\plume-office.ico"
Name: "{group}\卸载 {#MyAppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\plume-office.ico"; Tasks: desktopicon

[Registry]
Root: HKA; Subkey: "Software\Classes\PlumeOffice.Sheet"; ValueType: string; ValueData: "Plume Office 电子表格"; Flags: uninsdeletekey; Tasks: assoc_xlsx
Root: HKA; Subkey: "Software\Classes\PlumeOffice.Sheet\DefaultIcon"; ValueType: string; ValueData: """{app}\plume-sheet-doc.ico"",0"; Tasks: assoc_xlsx
Root: HKA; Subkey: "Software\Classes\PlumeOffice.Sheet\shell\open"; ValueType: string; ValueData: "使用 Plume Office 打开"; Tasks: assoc_xlsx
Root: HKA; Subkey: "Software\Classes\PlumeOffice.Sheet\shell\open\command"; ValueType: string; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: assoc_xlsx
Root: HKA; Subkey: "Software\Classes\.xlsx\OpenWithProgids"; ValueType: string; ValueName: "PlumeOffice.Sheet"; ValueData: ""; Flags: uninsdeletevalue; Tasks: assoc_xlsx
Root: HKA; Subkey: "Software\Classes\.xls\OpenWithProgids"; ValueType: string; ValueName: "PlumeOffice.Sheet"; ValueData: ""; Flags: uninsdeletevalue; Tasks: assoc_xlsx
Root: HKA; Subkey: "Software\Classes\.ods\OpenWithProgids"; ValueType: string; ValueName: "PlumeOffice.Sheet"; ValueData: ""; Flags: uninsdeletevalue; Tasks: assoc_xlsx

Root: HKA; Subkey: "Software\Classes\PlumeOffice.Doc"; ValueType: string; ValueData: "Plume Office 文字文档"; Flags: uninsdeletekey; Tasks: assoc_docx
Root: HKA; Subkey: "Software\Classes\PlumeOffice.Doc\DefaultIcon"; ValueType: string; ValueData: """{app}\plume-word-doc.ico"",0"; Tasks: assoc_docx
Root: HKA; Subkey: "Software\Classes\PlumeOffice.Doc\shell\open"; ValueType: string; ValueData: "使用 Plume Office 打开"; Tasks: assoc_docx
Root: HKA; Subkey: "Software\Classes\PlumeOffice.Doc\shell\open\command"; ValueType: string; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: assoc_docx
Root: HKA; Subkey: "Software\Classes\.docx\OpenWithProgids"; ValueType: string; ValueName: "PlumeOffice.Doc"; ValueData: ""; Flags: uninsdeletevalue; Tasks: assoc_docx

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "立即启动 {#MyAppName}"; Flags: nowait postinstall skipifsilent
