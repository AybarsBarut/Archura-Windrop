; windrop setup (Inno Setup 6). Built by scripts\build-installer.ps1 from build\stage.
; One exe installs everything: the client and service (self-contained, no .NET
; needed), the user-mode radios, awdld + Wintun, the native Rust AirDrop engine
; (windrop-airdrop.exe), native Rust protocol workers, the register-proxy
; driver, TAP-Windows, firewall rules and the service.
#define AppVersion "2.0.1"

[Setup]
AppId={{B89975A4-38C7-4D3B-A94D-7DA43474C625}
AppName=Archura Windrop
AppVersion={#AppVersion}
AppVerName=Archura Windrop {#AppVersion}
AppPublisher=Archura
AppPublisherURL=https://github.com/AybarsBarut/Archura-Windrop
AppSupportURL=https://github.com/AybarsBarut/Archura-Windrop/issues
AppUpdatesURL=https://github.com/AybarsBarut/Archura-Windrop/releases/latest
DefaultDirName={autopf}\Archura Windrop
DisableProgramGroupPage=yes
LicenseFile=..\LICENSE
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19041
#ifdef WpfRollback
OutputBaseFilename=rollback-wpf-{#AppVersion}-setup
#else
OutputBaseFilename=Archura-Windrop-Setup-v{#AppVersion}-win-x64
#endif
OutputDir=..\build
SolidCompression=yes
WizardStyle=modern
SetupIconFile=../app/assets/windrop.ico
UninstallDisplayIcon={app}\windrop.exe
UninstallDisplayName=Archura Windrop
CloseApplications=yes
; [Run] starts the new version in the chosen mode; do not let Setup restart
; the old copy separately (it would not know the chosen mode).
RestartApplications=no
VersionInfoVersion={#AppVersion}.0
VersionInfoCompany=Archura
VersionInfoDescription=Archura Windrop Windows Installer
VersionInfoProductName=Archura Windrop
VersionInfoProductVersion={#AppVersion}

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "tr"; MessagesFile: "compiler:Languages\Turkish.isl"
Name: "zh"; MessagesFile: "ChineseSimplified.isl"
Name: "zht"; MessagesFile: "ChineseTraditional.isl"
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "ko"; MessagesFile: "compiler:Languages\Korean.isl"
Name: "ja"; MessagesFile: "compiler:Languages\Japanese.isl"
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "uk"; MessagesFile: "compiler:Languages\Ukrainian.isl"

[CustomMessages]
Mcp=AI assistant (MCP)
tr.Mcp=Yapay zekâ asistanı (MCP)
zh.Mcp=AI 助手 (MCP)
zht.Mcp=AI 助手 (MCP)
ServiceDisabled=Archura Windrop was updated. AirDrop is paused because its Windows service is disabled.%n%nTo use it again, set windrop AirDrop to Automatic and start it in Windows Services.
tr.ServiceDisabled=Archura Windrop güncellendi. Windows hizmeti devre dışı olduğu için AirDrop duraklatıldı.%n%nTekrar kullanmak için Windows Hizmetler'de windrop AirDrop başlangıç türünü Otomatik olarak ayarlayıp başlatın.
zh.ServiceDisabled=Archura Windrop 已更新。Windows 服务仍处于禁用状态，AirDrop 暂停使用。%n%n如需恢复，请在 Windows「服务」中把 windrop AirDrop 的启动类型改为「自动」并启动。
zht.ServiceDisabled=Archura Windrop 已更新。Windows 服務仍處於停用狀態，AirDrop 暫停使用。%n%n如需恢復，請在 Windows「服務」中把 windrop AirDrop 的啟動類型改為「自動」並啟動。
zh.Installing=正在安装驱动、TAP 网卡、防火墙规则和 Archura Windrop 服务（约需 1 分钟）…
en.Installing=Installing the driver, TAP adapter, firewall rules and the Archura Windrop service (about a minute)…
tr.Installing=Sürücü, TAP bağdaştırıcısı, güvenlik duvarı kuralları ve Archura Windrop hizmeti kuruluyor (yaklaşık bir dakika)…
zh.Failed=Archura Windrop 的系统组件没有装好：%n%n%1%n%n完整日志：%2
en.Failed=Archura Windrop's system parts did not install:%n%n%1%n%nFull log: %2
tr.Failed=Archura Windrop sistem bileşenleri kurulamadı:%n%n%1%n%nTam günlük: %2
zh.StartNow=启动 Archura Windrop
en.StartNow=Start Archura Windrop
tr.StartNow=Archura Windrop'u başlat
zh.Desktop=创建桌面快捷方式
en.Desktop=Create a desktop shortcut
tr.Desktop=Masaüstü kısayolu oluştur
zh.ClashEgress=TUN 模式下自动选择 Clash 出站网卡（需要时启用）
en.ClashEgress=Follow Archura Windrop Wi-Fi in Clash clients (optional for TUN)
tr.ClashEgress=Clash istemcilerinde Archura Windrop Wi-Fi ağını izle (TUN için isteğe bağlı)
zht.Installing=正在安裝驅動程式、TAP 網路介面、防火牆規則及 Archura Windrop 服務（約需 1 分鐘）…
zht.Failed=無法安裝 Archura Windrop 的系統元件：%n%n%1%n%n完整記錄：%2
zht.StartNow=啟動 Archura Windrop
zht.Desktop=建立桌面捷徑
zht.ClashEgress=TUN 模式下自動選擇 Clash 出站網路介面（需要時啟用）
fr.Installing=Installation du pilote, de l’adaptateur TAP, des règles du pare-feu et du service Archura Windrop (environ une minute)…
fr.Failed=Impossible d’installer les composants système d’Archura Windrop :%n%n%1%n%nJournal complet : %2
fr.StartNow=Lancer Archura Windrop
fr.Desktop=Créer un raccourci sur le bureau
fr.ClashEgress=Suivre le Wi-Fi d’Archura Windrop dans Clash (option pour TUN)
es.Installing=Instalando el controlador, el adaptador TAP, las reglas del firewall y el servicio de Archura Windrop (aprox. un minuto)…
es.Failed=No se pudieron instalar los componentes del sistema de Archura Windrop:%n%n%1%n%nRegistro completo: %2
es.StartNow=Iniciar Archura Windrop
es.Desktop=Crear un acceso directo en el escritorio
es.ClashEgress=Seguir el Wi-Fi de Archura Windrop en Clash (opcional para TUN)
ko.Installing=드라이버, TAP 어댑터, 방화벽 규칙 및 Archura Windrop 서비스를 설치하는 중입니다(약 1분 소요)…
ko.Failed=Archura Windrop 시스템 구성 요소를 설치하지 못했습니다.%n%n%1%n%n전체 로그: %2
ko.StartNow=Archura Windrop 실행
ko.Desktop=바탕 화면 바로 가기 만들기
ko.ClashEgress=Clash에서 Archura Windrop Wi-Fi 자동 선택 (TUN 사용 시 선택 사항)
ja.Installing=ドライバー、TAP アダプター、ファイアウォール規則、Archura Windrop サービスをインストールしています（約 1 分）…
ja.Failed=Archura Windrop のシステムコンポーネントをインストールできませんでした。%n%n%1%n%n完全なログ：%2
ja.StartNow=Archura Windrop を起動
ja.Desktop=デスクトップにショートカットを作成
ja.ClashEgress=Clash で Archura Windrop の Wi-Fi に追従（TUN 利用時のオプション）
ru.Installing=Установка драйвера, адаптера TAP, правил брандмауэра и службы Archura Windrop (около минуты)…
ru.Failed=Не удалось установить системные компоненты Archura Windrop:%n%n%1%n%nПолный журнал: %2
ru.StartNow=Запустить Archura Windrop
ru.Desktop=Создать ярлык на рабочем столе
ru.ClashEgress=Следовать за Wi-Fi Archura Windrop в клиентах Clash (для режима TUN)
ru.ServiceDisabled=Archura Windrop обновлён. AirDrop приостановлен, потому что его служба Windows отключена.%n%nЧтобы снова пользоваться им, выберите для службы windrop AirDrop тип запуска «Автоматически» и запустите её в «Службах» Windows.
uk.Installing=Встановлення драйвера, адаптера TAP, правил брандмауера та служби Archura Windrop (близько хвилини)…
uk.Failed=Не вдалося встановити системні компоненти Archura Windrop:%n%n%1%n%nПовний журнал: %2
uk.StartNow=Запустити Archura Windrop
uk.Desktop=Створити ярлик на робочому столі
uk.ClashEgress=Стежити за Wi-Fi Archura Windrop у клієнтах Clash (для режиму TUN)
uk.ServiceDisabled=Archura Windrop оновлено. AirDrop призупинено, бо його службу Windows вимкнено.%n%nЩоб знову користуватися ним, установіть для служби windrop AirDrop тип запуску «Автоматично» і запустіть її в «Службах» Windows.

[Tasks]
#ifndef WpfRollback
Name: "mcp"; Description: "{cm:Mcp}"
#endif
Name: "desktop"; Description: "{cm:Desktop}"

[Files]
#ifdef WpfRollback
Source: "..\build\stage-wpf\*"; DestDir: "{tmp}\windrop-stage"; Flags: recursesubdirs ignoreversion deleteafterinstall
#else
Source: "..\build\stage\windrop-mcp.exe"; DestDir: "{tmp}\windrop-stage"; Tasks: mcp; Flags: ignoreversion deleteafterinstall
Source: "..\build\stage\*"; Excludes: "windrop-mcp.exe"; DestDir: "{tmp}\windrop-stage"; Flags: recursesubdirs ignoreversion deleteafterinstall
#endif

[Icons]
; The AppUserModelID lets Windows show Archura Windrop's notifications under its own name.
Name: "{autoprograms}\Archura Windrop\Archura Windrop"; Filename: "{app}\windrop.exe"; AppUserModelID: "windrop.app"
Name: "{autodesktop}\Archura Windrop"; Filename: "{app}\windrop.exe"; AppUserModelID: "windrop.app"; Tasks: desktop
; One-click rollback: gives the Wi-Fi card back to its vendor driver (restore.ps1).
Name: "{autoprograms}\Archura Windrop\Archura Windrop - restore Windows Wi-Fi"; Filename: "{app}\restore.cmd"; IconFilename: "{sys}\netshell.dll"; IconIndex: 0
; Diagnostic report for bug reports: logs and system details, redacted (report.ps1).
Name: "{autoprograms}\Archura Windrop\Archura Windrop - diagnostic report"; Filename: "{app}\report.cmd"; IconFilename: "{sys}\imageres.dll"; IconIndex: 76

[InstallDelete]
; Clean up legacy Archura Windrop v1.0.1 executable and shortcuts.
Type: files; Name: "{app}\Archura.Windrop.exe"
Type: files; Name: "{autoprograms}\Archura Windrop.lnk"
; Versions before 2.7.7 put the shortcuts straight into Programs.
Type: files; Name: "{autoprograms}\windrop.lnk"
Type: files; Name: "{autoprograms}\windrop - restore Windows Wi-Fi.lnk"
Type: files; Name: "{autoprograms}\windrop - diagnostic report.lnk"
; 2.5 and 2.6 also put these two there (#481); the plugin store replaced them.
Type: files; Name: "{autoprograms}\windrop - enable Clash TUN switching.lnk"
Type: files; Name: "{autoprograms}\windrop - disable Clash TUN switching.lnk"

[Run]
; Remove legacy v1.0.1 AirPrint/IPP firewall rules when upgrading in place.
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""Archura Windrop IPP"""; Flags: runhidden waituntilterminated
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""Archura Windrop mDNS"""; Flags: runhidden waituntilterminated
; Started as the signed-in user: the first start registers the Explorer
; send menu, Send To and the notification protocol for that user.
Filename: "{app}\windrop.exe"; Parameters: "{code:GetClientParameters}"; Description: "{cm:StartNow}"; Flags: postinstall nowait skipifsilent runasoriginaluser; Check: ShouldLaunchClient

[UninstallRun]
Filename: "{app}\windrop-flclash-link.exe"; Parameters: "--disable"; Flags: waituntilterminated skipifdoesntexist runhidden; RunOnceId: "windrop-clashegress"
Filename: "{app}\windrop.exe"; Parameters: "--unregister"; Flags: waituntilterminated skipifdoesntexist runhidden; RunOnceId: "windrop-unregister"
; -Inno keeps the running uninstaller alive and lets Setup remove the shortcuts,
; the Add/Remove Programs entry and its own files after uninstall.ps1 returns.
Filename: "{sys}\WindowsPowerShell\v1.0\powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\uninstall.ps1"" -Target ""{app}"" -Inno"; \
  Flags: runhidden waituntilterminated; RunOnceId: "windrop-uninstall"

[Code]
var
  InstallFailed: Boolean;
  ServiceDisabled: Boolean;

function CommandLineHas(const Switch: String): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
    if CompareText(ParamStr(I), Switch) = 0 then
      Result := True;
end;

// Windows networking installs do not depend on the AirDrop service.
function LanShareOnlyInstall: Boolean;
begin
  Result := FileExists(ExpandConstant('{app}\lan-share-only'));
end;

function GetClientParameters(Param: String): String;
begin
  if LanShareOnlyInstall then
    Result := '--settings'
  else
    Result := '';
end;

function ClashModuleOn: Boolean;
var
  Json: AnsiString;
begin
  Result := LoadStringFromFile(ExpandConstant('{app}\modules.json'), Json) and (Pos('"clash"', String(Json)) > 0);
end;

function ShouldLaunchClient: Boolean;
begin
  Result := not InstallFailed and (not ServiceDisabled or LanShareOnlyInstall);
end;

// install.ps1 runs in ssPostInstall, after Inno has copied the staging files.
// On failure the error dialog is the final result, not a success page (#845).
function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := (PageID = wpFinished) and InstallFailed;
end;

function GetCustomSetupExitCode: Integer;
begin
  if InstallFailed then
    Result := 1
  else
    Result := 0;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
  Lines: TArrayOfString;
  Err: String;
  LogPath: String;
  LaunchArgs: String;
  StartType: Cardinal;
  Watcher: String;
  WatcherCode: Integer;
  PowerShell: String;
  I: Integer;
begin
  if CurStep <> ssPostInstall then Exit;
  if RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'ArchuraWindrop', Watcher) and
      (Pos('archura.windrop.exe', Lowercase(Watcher)) > 0) then
    RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'ArchuraWindrop');
  Watcher := ExpandConstant('{app}\windrop-flclash-link.exe');
  if FileExists(Watcher) then
    if (not ExecAsOriginalUser(Watcher, '--stop', ExpandConstant('{app}'), SW_HIDE, ewWaitUntilTerminated, WatcherCode)) or
        (WatcherCode <> 0) then
      Log('Could not signal the previous Clash TUN watcher.');
  WizardForm.StatusLabel.Caption := CustomMessage('Installing');
  LogPath := ExpandConstant('{commonappdata}\windrop\install.log');
  // The files are copied by now, so the bar stood full and still for the half
  // minute or more the driver, TAP and service take, and looked stuck (#45):
  // let it run while install.ps1 works.
  WizardForm.ProgressGauge.Style := npbstMarquee;
  PowerShell := ExpandConstant('{win}\sysnative\WindowsPowerShell\v1.0\powershell.exe');
  if not FileExists(PowerShell) then
    PowerShell := ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe');
  try
    if not Exec(PowerShell,
        '-NoProfile -ExecutionPolicy Bypass -File "' + ExpandConstant('{tmp}\windrop-stage\install.ps1') +
        '" -Target "' + ExpandConstant('{app}') + '" -Modules auto',
        '', SW_HIDE, ewWaitUntilTerminated, Code) then
      Code := -1;
  finally
    WizardForm.ProgressGauge.Style := npbstNormal;
  end;
  if Code <> 0 then
  begin
    InstallFailed := True;
    // install.ps1 writes UTF-8 (with a BOM); LoadStringFromFile read it as ANSI,
    // which garbled Windows' own Chinese error text and showed the BOM as a stray character.
    Err := '';
    // Before ACL setup succeeds, any old error file or transcript is stale.
    if Code = 935 then
    begin
      Err := 'icacls.exe: ' + ExpandConstant('{commonappdata}\windrop') + ' (935)';
      LogPath := '-';
    end
    else if LoadStringsFromFile(ExpandConstant('{commonappdata}\windrop\install-error.txt'), Lines) then
      for I := 0 to GetArrayLength(Lines) - 1 do
        Err := Err + Lines[I] + #13#10;
    Err := Trim(Err);
    if Err = '' then
      Err := 'install.ps1 exit code ' + IntToStr(Code);
    SuppressibleMsgBox(FmtMessage(CustomMessage('Failed'), [Err, LogPath]), mbError, MB_OK, IDOK);
  end
  else
  begin
    // Clash TUN switching stays on after an update when the plugin store had it on.
    if ClashModuleOn and FileExists(Watcher) then
      if not ExecAsOriginalUser(Watcher, '--enable', ExpandConstant('{app}'), SW_HIDE, ewNoWait, Code) then
        Log(Format('Could not enable the Clash TUN watcher (error %d).', [Code]));
    // The Wi-Fi recovery script disables the service; keep it that way (#199).
    if RegQueryDWordValue(HKLM, 'SYSTEM\CurrentControlSet\Services\WinDropService', 'Start', StartType) and
        (StartType = 4) and not LanShareOnlyInstall then
    begin
      ServiceDisabled := True;
      Log('WinDropService is disabled. Skipping client launch.');
      if not WizardSilent then
        SuppressibleMsgBox(CustomMessage('ServiceDisabled'), mbInformation, MB_OK, IDOK);
    end
    else if WizardSilent then
    begin
      // Non-postinstall [Run] entries execute before this hook copies the new client.
      LaunchArgs := '--background';
      if CommandLineHas('/SHOWAPP') then
        if LanShareOnlyInstall then LaunchArgs := '--settings' else LaunchArgs := '';
      if not ExecAsOriginalUser(ExpandConstant('{app}\windrop.exe'), LaunchArgs,
          ExpandConstant('{app}'), SW_SHOWNORMAL, ewNoWait, Code) then
        Log(Format('Could not start the installed client (error %d).', [Code]));
    end;
  end;
end;
