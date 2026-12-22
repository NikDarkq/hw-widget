; Установщик HW Widget одним файлом: cargo build --release, потом ISCC installer\hw-widget.iss (Inno Setup 7).
;
; Обычная установка — с правами администратора: драйвер PawnIO, задание Планировщика (виджет
; запускается сразу с правами, без вопроса Windows) и папка, в которую может писать только админ.
; Без прав: HW-Widget-Setup.exe /CURRENTUSER — всё работает, кроме температуры процессора.
; Адрес репозитория для «Параметры → Приложения» — ключом: ISCC /DUrl=https://github.com/...

#define Exe "..\target\release\hw-widget.exe"
#define Version GetStringFileInfo(Exe, "ProductVersion")

[Setup]
AppId={{5B0D3C1E-6E4B-4C55-9C2A-7C1B6C0E8A31}
AppName=HW Widget
AppVersion={#Version}
AppPublisher=HW Widget
#ifdef Url
AppPublisherURL={#Url}
AppSupportURL={#Url}/issues
#endif
VersionInfoVersion={#Version}
DefaultDirName={autopf}\HW Widget
; Папку спрашиваем при первой установке, обновление идёт в неё же (ShouldSkipPage). Проверяем её сами (NextButtonClick).
DisableDirPage=no
DirExistsWarning=no
DisableProgramGroupPage=yes
DisableReadyPage=yes
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=commandline
SetupArchitecture=x64
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
; Windows 10 1809: с неё начинается драйвер PawnIO.
MinVersion=10.0.17763
WizardStyle=modern dynamic windows11
SetupIconFile=..\assets\hw-widget.ico
WizardImageFile=wizard.png
WizardSmallImageFile=wizard-small.png
UninstallDisplayIcon={app}\hw-widget.exe
UninstallDisplayName=HW Widget
OutputDir=..\dist
OutputBaseFilename=HW-Widget-Setup-{#Version}
SolidCompression=yes
; Виджет закрываем сами, а сервер агентов переименовываем (PrepareToInstall).
CloseApplications=no
; Язык спрашиваем, предлагая английский: первый в списке. Выбранный получит и виджет ([Run]).
LanguageDetectionMethod=none

[Languages]
Name: en; MessagesFile: compiler:Default.isl
Name: ru; MessagesFile: compiler:Languages\Russian.isl

[Messages]
; Следующей страницы нет, и на кнопке написано «Установить» (CurPageChanged).
en.SelectTasksLabel2=Select the additional tasks you want Setup to perform while installing [name], then click Install.
ru.SelectTasksLabel2=Выберите дополнительные задачи, которые должны выполниться при установке [name], после этого нажмите «Установить»:

[CustomMessages]
en.Autostart=Start with Windows
ru.Autostart=Запускать вместе с Windows
en.Driver=Install the PawnIO driver (without it the CPU temperature is not available)
ru.Driver=Установить драйвер PawnIO (без него не видно температуру процессора)
en.DriverFailed=The PawnIO driver was not installed (code %1). The widget will work, but without the CPU temperature.
ru.DriverFailed=Драйвер PawnIO не установился (код %1). Виджет будет работать, но без температуры процессора.
en.OldDriver=An older PawnIO driver is already installed, and this installer cannot update it. If the widget does not show the CPU temperature, uninstall PawnIO in Settings > Apps and run this installer again.
ru.OldDriver=Уже установлен старый драйвер PawnIO, обновить его этот установщик не может. Если виджет не покажет температуру процессора, удалите PawnIO в «Параметры → Приложения» и запустите установщик ещё раз.
en.UnsafeFolder=HW Widget runs with administrator rights, so nobody else must be able to replace its files. Choose a new or empty folder in Program Files or directly on an NTFS drive that always stays in this PC, for example %1.
ru.UnsafeFolder=HW Widget работает с правами администратора, поэтому никто другой не должен иметь возможности подменить его файлы. Выберите новую или пустую папку в Program Files или прямо в корне внутреннего диска NTFS, например %1.
en.InstallingDriver=Installing the driver...
ru.InstallingDriver=Устанавливаю драйвер...

[Tasks]
Name: autostart; Description: {cm:Autostart}; Check: FirstInstall
Name: desktop; Description: {cm:CreateDesktopIcon}; Flags: unchecked
Name: driver; Description: {cm:Driver}; Check: NeedsDriver

[Dirs]
; Создаёт её уже PrepareToInstall, а убрать всё равно должен деинсталлятор.
Name: {app}; Flags: uninsalwaysuninstall

[Files]
Source: {#Exe}; DestDir: {app}; Flags: ignoreversion
Source: ..\target\release\hw-read.exe; DestDir: {app}; Flags: ignoreversion
Source: ..\target\release\hw-mcp.exe; DestDir: {app}; Flags: ignoreversion
Source: ..\LICENSE; DestDir: {app}; DestName: LICENSE.txt; Flags: ignoreversion
Source: ..\THIRD-PARTY-LICENSES.txt; DestDir: {app}; Flags: ignoreversion
Source: ..\assets\PawnIO-Modules-COPYING.txt; DestDir: {app}; Flags: ignoreversion
Source: PawnIO_setup.exe; DestDir: {tmp}; Tasks: driver; Flags: deleteafterinstall; AfterInstall: InstallDriver; Hash: 1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032

[Icons]
Name: {autoprograms}\HW Widget; Filename: {app}\hw-widget.exe
Name: {autodesktop}\HW Widget; Filename: {app}\hw-widget.exe; Tasks: desktop

[Run]
Filename: {app}\hw-widget.exe; Parameters: --register-task; Check: IsAdminInstallMode
; Язык и автозапуск — настройки пользователя, а не администратора, от чьего имени идёт установка. При
; обновлении их не трогаем: с тех пор пользователь мог передумать в меню виджета.
Filename: {app}\hw-widget.exe; Parameters: --language {language}; Check: FirstInstall; Flags: runasoriginaluser
Filename: {app}\hw-widget.exe; Parameters: --autostart-on; Tasks: autostart; Check: FirstInstall; Flags: runasoriginaluser
Filename: {app}\hw-widget.exe; Parameters: --autostart-off; Tasks: not autostart; Check: FirstInstall; Flags: runasoriginaluser
Filename: {app}\hw-widget.exe; Description: {cm:LaunchProgram,HW Widget}; Flags: postinstall nowait skipifsilent
; Тихое обновление возвращает виджет, если он работал.
Filename: {app}\hw-widget.exe; Parameters: --autostart; Check: WasRunning; Flags: nowait runasoriginaluser skipifnotsilent

[UninstallRun]
Filename: {app}\hw-widget.exe; Parameters: --quit; RunOnceId: Quit
; Виджет в сеансе другого пользователя --quit не видит.
Filename: {sys}\taskkill.exe; Parameters: /f /im hw-widget.exe; Flags: runhidden; RunOnceId: Others
Filename: {sys}\taskkill.exe; Parameters: /f /im hw-mcp.exe; Flags: runhidden; RunOnceId: Server

[UninstallDelete]
Type: files; Name: {app}\*.old

[Code]
type
  TSecurityAttributes = record
    Length, Descriptor, Inherit: Int64; { в 64-разрядной Windows поля выровнены по 8 байт }
  end;

var
  DriverNeedsRestart, Running: Boolean;
  OldServer, OldWidget: String;

function GetDriveType(Root: String): LongWord;
  external 'GetDriveTypeW@kernel32.dll stdcall';
function GetVolumeInformation(Root: String; Name, NameSize, Serial, MaxLength: LongWord; var Flags: LongWord; Fs, FsSize: LongWord): BOOL;
  external 'GetVolumeInformationW@kernel32.dll stdcall';
function ConvertStringSecurityDescriptor(Text: String; Revision: LongWord; var Descriptor: Int64; Size: Int64): BOOL;
  external 'ConvertStringSecurityDescriptorToSecurityDescriptorW@advapi32.dll stdcall';
function CreateDirectory(Path: String; var Security: TSecurityAttributes): BOOL;
  external 'CreateDirectoryW@kernel32.dll stdcall';

{ Прежняя установка на диске, которого больше нет, не в счёт: обновлять там нечего. }
function FirstInstall: Boolean;
begin
  Result := (WizardForm.PrevAppDir = '') or not DirExists(AddBackslash(ExtractFileDrive(WizardForm.PrevAppDir)));
end;

function WasRunning: Boolean;
begin
  Result := Running;
end;

{ Драйвер ставит только администратор; установленный другой программой не трогаем, если он не старый. }
function NeedsDriver: Boolean;
var
  Installed: String;
  Have, Want: Int64;
begin
  Result := IsAdminInstallMode;
  if RegQueryStringValue(HKLM, 'SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO', 'DisplayVersion', Installed) and
     StrToVersion(Installed, Have) and StrToVersion('2.2.0.0', Want) then
    Result := Result and (ComparePackedVersion(Have, Want) < 0);
end;

procedure InstallDriver;
var
  Code: Integer;
begin
  WizardForm.StatusLabel.Caption := CustomMessage('InstallingDriver');
  if not Exec(ExpandConstant('{tmp}\PawnIO_setup.exe'), '-install -silent', '', SW_HIDE, ewWaitUntilTerminated, Code) then
    Code := -1;
  DriverNeedsRestart := Code = 3010;
  if Code = 183 then { поверх PawnIO 2.0 он не ставится }
    SuppressibleMsgBox(CustomMessage('OldDriver'), mbInformation, MB_OK, IDOK)
  else if (Code <> 0) and not DriverNeedsRestart then
    SuppressibleMsgBox(FmtMessage(CustomMessage('DriverFailed'), [IntToStr(Code)]), mbInformation, MB_OK, IDOK);
end;

function NeedRestart: Boolean;
begin
  Result := DriverNeedsRestart;
end;

function HasForeignFiles(const Dir: String): Boolean;
var
  Found: TFindRec;
begin
  Result := False;
  if (CompareText(Dir, WizardForm.PrevAppDir) = 0) or not FindFirst(Dir + '\*', Found) then
    Exit; { прежняя установка или новая папка }
  try
    repeat
      Result := (Found.Name <> '.') and (Found.Name <> '..');
    until Result or not FindNext(Found);
  finally
    FindClose(Found);
  end;
end;

{ Страницы «Всё готово к установке» нет, поэтому «Установить» написано на последней перед ней. }
procedure CurPageChanged(PageId: Integer);
begin
  case PageId of
    wpSelectTasks: WizardForm.NextButton.Caption := SetupMessage(msgButtonInstall);
    wpFinished: WizardForm.NextButton.Caption := SetupMessage(msgButtonFinish);
  else
    WizardForm.NextButton.Caption := SetupMessage(msgButtonNext);
  end;
end;

function InProgramFiles(const Dir: String): Boolean;
begin
  Result := Pos(Lowercase(ExpandConstant('{commonpf}\')), Lowercase(Dir)) = 1;
end;

{ Где программу, которая запускается с правами администратора, никто не подменит: Program Files или папка
  прямо в корне диска. Папку поглубже закрывать бесполезно — любой переименует её родителя и поставит на то
  же место свою. На FAT прав у файлов нет вовсе. }
function SafeFolder(const Dir: String): Boolean;
var
  Parent: String;
  Flags: LongWord;
begin
  Parent := AddBackslash(ExtractFileDir(Dir));
  Result := InProgramFiles(Dir);
  if not Result and (Length(Parent) = 3) and (GetDriveType(Parent) = 3 { DRIVE_FIXED }) then
    if GetVolumeInformation(Parent, 0, 0, 0, 0, Flags, 0, 0) then
      Result := Flags and 8 <> 0; { FILE_PERSISTENT_ACLS }
end;

function UnsafeFolder: String;
begin
  Result := FmtMessage(CustomMessage('UnsafeFolder'), [ExpandConstant('{commonpf}\HW Widget')]);
end;

function ShouldSkipPage(PageId: Integer): Boolean;
begin
  Result := (PageId = wpSelectDir) and not FirstInstall;
end;

{ Обновление идёт в прежнюю папку, даже если в командной строке (/DIR) указана другая: страница выбора папки пропущена,
  проверить другую некому, а прежняя копия осталась бы на диске ничьей. }
procedure InitializeWizard;
begin
  if not FirstInstall then
    WizardForm.DirEdit.Text := WizardForm.PrevAppDir
  else if WizardForm.DirEdit.Text = WizardForm.PrevAppDir then
    WizardForm.DirEdit.Text := ExpandConstant('{autopf}\HW Widget');
end;

{ Папка у виджета своя: в чужую не ставим. }
function NextButtonClick(PageId: Integer): Boolean;
var
  Dir: String;
begin
  Result := True;
  if PageId = wpSelectDir then begin
    Dir := RemoveBackslashUnlessRoot(WizardDirValue);
    if HasForeignFiles(RemoveBackslash(Dir)) then
      WizardForm.DirEdit.Text := AddBackslash(Dir) + 'HW Widget';
    Result := not IsAdminInstallMode or SafeFolder(ExpandFileName(WizardForm.DirEdit.Text));
    if not Result then begin
      WizardForm.DirEdit.Text := Dir;
      SuppressibleMsgBox(UnsafeFolder, mbError, MB_OK, IDOK);
    end;
  end;
end;

{ Никто другой не должен иметь возможности подменить программу с правами администратора. Program Files так и
  устроена, а остальным папкам права задаём, создавая их: SYSTEM и администраторам — всё, пользователям и программам
  из песочниц Windows — читать и запускать. Готовую папку закрывать поздно: её мог приготовить кто-то другой, чтобы
  остаться владельцем, или подложить вместо неё ссылку на свою. Пустую удаляем, а непустая бывает только при обновлении. }
function OwnFolder(const App: String): Boolean;
var
  Security: TSecurityAttributes;
begin
  Result := not FirstInstall;
  RemoveDir(App);
  Security.Length := 24;
  if ConvertStringSecurityDescriptor('O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200A9;;;BU)(A;OICI;0x1200A9;;;AC)', 1, Security.Descriptor, 0) then
    if CreateDirectory(App, Security) then
      Result := True;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  App: String;
  Code: Integer;
begin
  App := ExpandConstant('{app}');
  if IsAdminInstallMode and not InProgramFiles(App) and not OwnFolder(App) then begin
    Result := UnsafeFolder;
    Exit;
  end;
  Running := FindWindowByClassName('hw-widget') <> 0;
  { Закрываем своей копией: работающий виджет мог стоять и в другой папке. }
  ExtractTemporaryFile('hw-widget.exe');
  Exec(ExpandConstant('{tmp}\hw-widget.exe'), '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
  { Сервер держат запущенным агенты, а виджет мог остаться в сеансе другого пользователя. Заменить работающую
    программу нельзя, а переименовать можно: старые доработают, новые сеансы возьмут новую. }
  OldServer := GenerateUniqueName(App, '.old');
  RenameFile(App + '\hw-mcp.exe', OldServer);
  OldWidget := GenerateUniqueName(App, '.old');
  RenameFile(App + '\hw-widget.exe', OldWidget);
end;

{ Новые программы на месте — прежние удаляем; установка сорвалась — возвращаем (поверх новых RenameFile не запишет). }
procedure DeinitializeSetup;
begin
  if OldWidget = '' then
    Exit;
  RenameFile(OldServer, ExpandConstant('{app}\hw-mcp.exe'));
  RenameFile(OldWidget, ExpandConstant('{app}\hw-widget.exe'));
  DelTree(ExpandConstant('{app}\*.old'), False, True, False);
end;

{ Задания Планировщика: у каждого, кто ставил виджет, своё (src/start.rs). }
procedure DeleteTasks;
var
  Service, Folder, Tasks: Variant;
  I: Integer;
begin
  try
    Service := CreateOleObject('Schedule.Service');
    Service.Connect;
    Folder := Service.GetFolder('\');
    Tasks := Folder.GetTasks(0);
    for I := Tasks.Count downto 1 do
      if Pos('HW Widget ', Tasks.Item(I).Name) = 1 then
        Folder.DeleteTask(Tasks.Item(I).Name, 0);
  except
    Log(GetExceptionMessage);
  end;
end;

{ Удаляет администратор, а автозапуск и настройки лежат у пользователей; видны профили тех, кто сейчас вошёл.
  После удаления, а не до: закрываясь, виджет ещё пишет, кто читал последним. }
procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Users: TArrayOfString;
  I: Integer;
begin
  if Step <> usPostUninstall then
    Exit;
  if IsAdminInstallMode then
    DeleteTasks;
  if RegGetSubkeyNames(HKEY_USERS, '', Users) then
    for I := 0 to GetArrayLength(Users) - 1 do begin
      RegDeleteValue(HKEY_USERS, Users[I] + '\Software\Microsoft\Windows\CurrentVersion\Run', 'HW Widget');
      RegDeleteValue(HKEY_USERS, Users[I] + '\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run', 'HW Widget');
      RegDeleteKeyIncludingSubkeys(HKEY_USERS, Users[I] + '\Software\hw-widget');
    end;
end;
