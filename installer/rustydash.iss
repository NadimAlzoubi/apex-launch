; Offline installer for RustyDash, for the current user, without
; administrator rights. Build it with scripts\build-installer.ps1, which passes
; AppVersion and Licenses. Needs Inno Setup 6.5 or later.
;
; Silent installation:
;   rustydash-setup.exe /VERYSILENT /TASKS="startup,startmenu,path" /HOTKEY="Ctrl+Space" /CLIPBOARD=off
;
; The program updates itself with /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /UPDATE.
; Then "Start with Windows" stays as it is set in the program, and the window opens
; again at the end, also when the update failed.

#ifndef AppVersion
  #error Run scripts\build-installer.ps1, or pass /DAppVersion=x.y.z
#endif
#ifndef Licenses
  #error Run scripts\build-installer.ps1, or pass /DLicenses=folder
#endif
; Changed only for testing next to a real installation.
#ifndef AppName
  #define AppName "RustyDash"
#endif
#ifndef ConfigFolder
  #define ConfigFolder "{userappdata}\RustyDash"
#endif
; Up to version 0.8.0 the program had this name. It is replaced, and the new
; program takes over its settings and data when it first starts.
#ifndef OldName
  #define OldName "apex-launch"
#endif
#ifndef OldConfigFolder
  #define OldConfigFolder "{userappdata}\apex-launch"
#endif

[Setup]
AppId={#AppName}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=RustyDash contributors
AppPublisherURL=https://github.com/NadimAlzoubi/rustydash
VersionInfoVersion={#AppVersion}
DefaultDirName={autopf}\{#AppName}
PrivilegesRequired=lowest
DisableProgramGroupPage=yes
DisableDirPage=auto
DisableWelcomePage=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
LicenseFile=..\LICENSE
SetupIconFile=..\crates\app-ui\assets\rustydash.ico
UninstallDisplayIcon={app}\rustydash.exe
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
; Makes Windows show a changed program icon at once.
ChangesAssociations=yes
ChangesEnvironment=yes
; The program is asked to quit in PrepareToInstall instead.
CloseApplications=no
OutputDir=..\dist
OutputBaseFilename=rustydash-{#AppVersion}-setup

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "ar"; MessagesFile: "compiler:Languages\Arabic.isl"

[CustomMessages]
en.Startup=Start with Windows
ar.Startup=التشغيل مع Windows
en.StartMenu=Start menu shortcut
ar.StartMenu=اختصار في قائمة ابدأ
en.Desktop=Desktop shortcut
ar.Desktop=اختصار على سطح المكتب
en.Path=Add to PATH, to start it from a terminal
ar.Path=إضافة إلى PATH لتشغيله من سطر الأوامر
en.PinTask=Show how to pin the search button to the taskbar
ar.PinTask=عرض طريقة تثبيت زر البحث في شريط المهام
en.ConfigTitle=First settings
ar.ConfigTitle=الإعدادات الأولى
en.ConfigText=You can change these later in config.toml.
ar.ConfigText=يمكنك تغييرها لاحقًا من ملف config.toml.
en.Hotkey=Shortcut that opens the launcher:
ar.Hotkey=الاختصار الذي يفتح البرنامج:
en.Clipboard=Keep a clipboard history (stored on this PC, not encrypted)
ar.Clipboard=حفظ سجل الحافظة (على هذا الجهاز ودون تشفير)
en.PinTitle=Pin to the taskbar
ar.PinTitle=التثبيت في شريط المهام
en.PinSub=Windows lets only you do this, not an installer.
ar.PinSub=لا يسمح Windows لبرامج التثبيت بذلك، فالخطوة لك.
en.PinText=The golden peak of RustyDash is now on your taskbar.%n%n1.  Right-click it.%n2.  Choose "Pin to taskbar".%n3.  Drag it to where you want it.%n%nWithout pinning, it is there whenever RustyDash is running.
ar.PinText=ظهرت الآن أيقونة القمة الذهبية على شريط المهام.%n%n1.  انقر عليها بالزر الأيمن.%n2.  اختر «تثبيت في شريط المهام».%n3.  اسحبها إلى المكان الذي تريده.%n%nوحتى دون تثبيت، تبقى ظاهرة ما دام البرنامج يعمل.
en.PinDone=I have pinned it
ar.PinDone=ثبّتّها
en.PinLater=You have not ticked "I have pinned it". Continue without pinning? You can do it at any time.
ar.PinLater=لم تحدد «ثبّتّها». هل تريد المتابعة دون تثبيت؟ يمكنك فعل ذلك في أي وقت.
en.InUse=RustyDash is still running. Quit it from its icon next to the clock and try again.
ar.InUse=ما زال البرنامج يعمل. أغلقه من أيقونته بجانب الساعة ثم حاول مجددًا.
en.RemoveData=Also delete your settings, clipboard history, snippets and notes?
ar.RemoveData=هل تريد أيضًا حذف الإعدادات وسجل الحافظة والنصوص المحفوظة والملاحظات؟

[Tasks]
Name: "startup"; Description: "{cm:Startup}"
Name: "startmenu"; Description: "{cm:StartMenu}"
Name: "desktop"; Description: "{cm:Desktop}"; Flags: unchecked
Name: "path"; Description: "{cm:Path}"; Flags: unchecked
Name: "pin"; Description: "{cm:PinTask}"

[Files]
Source: "{#Licenses}\*"; DestDir: "{app}\licenses"; Flags: ignoreversion
; The last one: if another file fails, the program is still the one from before.
Source: "..\dist\rustydash.exe"; DestDir: "{app}"; Flags: ignoreversion; AfterInstall: RemoveOldProgram
Source: "..\crates\core-engine\src\default-config.toml"; Flags: dontcopy

[Icons]
Name: "{userprograms}\{#AppName}"; Filename: "{app}\rustydash.exe"; Tasks: startmenu
Name: "{userdesktop}\{#AppName}"; Filename: "{app}\rustydash.exe"; Tasks: desktop

[Run]
; The program changes its configuration and the registry together.
Filename: "{app}\rustydash.exe"; Parameters: "--set-startup on"; Tasks: startup; Flags: runhidden; Check: not IsUpdate
Filename: "{app}\rustydash.exe"; Parameters: "--set-startup off"; Tasks: not startup; Flags: runhidden; Check: not IsUpdate
Filename: "{app}\rustydash.exe"; Parameters: "--hidden"; Flags: nowait; Check: ShouldStart and not IsUpdate
Filename: "{app}\rustydash.exe"; Parameters: "--updated"; Flags: nowait; Check: IsUpdate

[Code]
const
  EnvironmentKey = 'Environment';
  OldKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{#OldName}_is1';

var
  ConfigPage, PinPage: TWizardPage;
  HotkeyBox: TNewComboBox;
  ClipboardBox, PinBox: TNewCheckBox;
  Stopped, Installed, TasksChosen: Boolean;

function ConfigFile: String;
begin
  Result := ExpandConstant('{#ConfigFolder}\config.toml');
end;

{ Existing settings are never overwritten, nor those of the old name. }
function HasConfig: Boolean;
begin
  Result := FileExists(ConfigFile) or FileExists(ExpandConstant('{#OldConfigFolder}\config.toml'));
end;

{ Where the program with the old name is, or ''. }
function OldFolder: String;
begin
  if not RegQueryStringValue(HKCU, OldKey, 'Inno Setup: App Path', Result) then Result := '';
end;

function HasParameter(Name: String): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
    if CompareText(ParamStr(I), Name) = 0 then Result := True;
end;

{ /NOSTART leaves the program closed, for deployment tools. }
function ShouldStart: Boolean;
begin
  Result := not HasParameter('/NOSTART');
end;

{ Started by the program itself. }
function IsUpdate: Boolean;
begin
  Result := HasParameter('/UPDATE');
end;

procedure InitializeWizard;
var
  Caption: TNewStaticText;
begin
  ConfigPage := CreateCustomPage(wpSelectTasks, CustomMessage('ConfigTitle'), CustomMessage('ConfigText'));
  Caption := TNewStaticText.Create(ConfigPage);
  Caption.Parent := ConfigPage.Surface;
  Caption.Caption := CustomMessage('Hotkey');
  HotkeyBox := TNewComboBox.Create(ConfigPage);
  HotkeyBox.Parent := ConfigPage.Surface;
  HotkeyBox.Style := csDropDownList;
  HotkeyBox.Top := Caption.Top + Caption.Height + ScaleY(6);
  HotkeyBox.Width := ScaleX(200);
  HotkeyBox.Items.Add('Alt+Space');
  HotkeyBox.Items.Add('Ctrl+Space');
  HotkeyBox.Items.Add('Ctrl+Shift+Space');
  HotkeyBox.Items.Add('Win+Shift+Space');
  HotkeyBox.ItemIndex := HotkeyBox.Items.IndexOf(ExpandConstant('{param:hotkey|Alt+Space}'));
  if HotkeyBox.ItemIndex < 0 then HotkeyBox.ItemIndex := 0;
  ClipboardBox := TNewCheckBox.Create(ConfigPage);
  ClipboardBox.Parent := ConfigPage.Surface;
  ClipboardBox.Top := HotkeyBox.Top + HotkeyBox.Height + ScaleY(18);
  ClipboardBox.Width := ConfigPage.SurfaceWidth;
  ClipboardBox.Height := ScaleY(20);
  ClipboardBox.Caption := CustomMessage('Clipboard');
  ClipboardBox.Checked := CompareText(ExpandConstant('{param:clipboard|on}'), 'off') <> 0;

  PinPage := CreateCustomPage(wpInstalling, CustomMessage('PinTitle'), CustomMessage('PinSub'));
  Caption := TNewStaticText.Create(PinPage);
  Caption.Parent := PinPage.Surface;
  Caption.AutoSize := False;
  Caption.WordWrap := True;
  Caption.Width := PinPage.SurfaceWidth;
  Caption.Height := ScaleY(130);
  Caption.Caption := CustomMessage('PinText');
  PinBox := TNewCheckBox.Create(PinPage);
  PinBox.Parent := PinPage.Surface;
  PinBox.Top := Caption.Height + ScaleY(12);
  PinBox.Width := PinPage.SurfaceWidth;
  PinBox.Height := ScaleY(20);
  PinBox.Caption := CustomMessage('PinDone');
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := False;
  if PageID = ConfigPage.ID then Result := HasConfig;
  if PageID = PinPage.ID then Result := not WizardIsTaskSelected('pin') or not ShouldStart;
end;

{ The same choices as when the program had its old name. }
procedure CurPageChanged(CurPageID: Integer);
var
  Tasks: String;
begin
  if (CurPageID <> wpSelectTasks) or TasksChosen then Exit;
  TasksChosen := True;
  if (OldFolder = '') or (ExpandConstant('{param:tasks|}') <> '') then Exit;
  if RegQueryStringValue(HKCU, OldKey, 'Inno Setup: Deselected Tasks', Tasks) and (Tasks <> '') then begin
    StringChangeEx(Tasks, ',', ',!', True);
    WizardSelectTasks('!' + Tasks);
  end;
  if RegQueryStringValue(HKCU, OldKey, 'Inno Setup: Selected Tasks', Tasks) then WizardSelectTasks(Tasks);
end;

function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if (CurPageID = PinPage.ID) and not PinBox.Checked then
    Result := SuppressibleMsgBox(CustomMessage('PinLater'), mbConfirmation, MB_YESNO, IDYES) = IDYES;
end;

{ Ask the running program to quit; Windows unlocks the file a moment later. }
function StopProgram(Program_: String): Boolean;
var
  Code, Attempt: Integer;
  Stream: TFileStream;
begin
  Result := True;
  if not FileExists(Program_) then Exit;
  Exec(Program_, '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
  for Attempt := 1 to 50 do begin
    try
      Stream := TFileStream.Create(Program_, fmOpenReadWrite);
      Stream.Free;
      Exit;
    except
      Sleep(200);
    end;
  end;
  Result := False;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Stopped := True;
  if not StopProgram(ExpandConstant('{app}\rustydash.exe')) then Result := CustomMessage('InUse');
  if (OldFolder <> '') and not StopProgram(OldFolder + '\apex-launch.exe') then Result := CustomMessage('InUse');
end;

{ The new program is in place. The uninstaller of the old one removes its
  files, shortcuts and PATH entry, and keeps the user's data. Without the .exe
  it cannot turn off "Start with Windows" in settings that are still needed. }
procedure RemoveOldProgram;
var
  Folder: String;
  Code: Integer;
begin
  Folder := OldFolder;
  if (Folder = '') or not FileExists(Folder + '\unins000.exe') then Exit;
  DeleteFile(Folder + '\apex-launch.exe');
  Exec(Folder + '\unins000.exe', '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

procedure WriteConfig;
var
  Lines: TArrayOfString;
  I: Integer;
begin
  if HasConfig then Exit;
  ExtractTemporaryFile('default-config.toml');
  if not LoadStringsFromFile(ExpandConstant('{tmp}\default-config.toml'), Lines) then Exit;
  for I := 0 to GetArrayLength(Lines) - 1 do begin
    if Lines[I] = 'hotkey = "Alt+Space"' then Lines[I] := 'hotkey = "' + HotkeyBox.Text + '"';
    if (Lines[I] = 'language = "system"') and (ActiveLanguage = 'ar') then Lines[I] := 'language = "ar"';
    if (Lines[I] = 'enabled = true') and not ClipboardBox.Checked then Lines[I] := 'enabled = false';
  end;
  ForceDirectories(ExtractFileDir(ConfigFile));
  SaveStringsToUTF8FileWithoutBOM(ConfigFile, Lines, False);
end;

{ PATH of this user without our folder. Other entries stay exactly as they are. }
function WithoutFolder(Path, Folder: String): String;
var
  At: Integer;
  Entry: String;
begin
  Result := '';
  Path := Path + ';';
  while Path <> '' do begin
    At := Pos(';', Path);
    Entry := Copy(Path, 1, At - 1);
    Delete(Path, 1, At);
    if (Entry <> '') and (CompareText(RemoveBackslash(Entry), Folder) <> 0) then begin
      if Result <> '' then Result := Result + ';';
      Result := Result + Entry;
    end;
  end;
end;

procedure SetPath(Add: Boolean);
var
  Old, New, Folder: String;
begin
  Folder := ExpandConstant('{app}');
  if not RegQueryStringValue(HKCU, EnvironmentKey, 'Path', Old) then begin
    { Unreadable is not the same as missing: never replace what is there. }
    if RegValueExists(HKCU, EnvironmentKey, 'Path') then Exit;
    Old := '';
  end;
  if Pos(';' + Lowercase(Folder) + ';', ';' + Lowercase(Old) + ';') > 0 then begin
    if Add then Exit;
  end else if not Add then Exit;
  New := WithoutFolder(Old, Folder);
  if Add then begin
    if New <> '' then New := New + ';';
    New := New + Folder;
  end;
  { REG_EXPAND_SZ, so that entries such as %USERPROFILE%\bin keep working. }
  RegWriteExpandStringValue(HKCU, EnvironmentKey, 'Path', New);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssInstall then WriteConfig;
  if CurStep = ssPostInstall then begin
    SetPath(WizardIsTaskSelected('path'));
    Installed := True;
  end;
end;

{ The user wanted a newer program, not to lose the old one. }
procedure DeinitializeSetup;
var
  Code: Integer;
begin
  if IsUpdate and Stopped and not Installed then
    Exec(ExpandConstant('{app}\rustydash.exe'), '--update-failed', '', SW_SHOWNORMAL, ewNoWait, Code);
end;

function InitializeUninstall: Boolean;
begin
  Result := StopProgram(ExpandConstant('{app}\rustydash.exe'));
  if not Result then SuppressibleMsgBox(CustomMessage('InUse'), mbError, MB_OK, IDOK);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Code: Integer;
begin
  if CurUninstallStep = usUninstall then begin
    Exec(ExpandConstant('{app}\rustydash.exe'), '--set-startup off', '', SW_HIDE, ewWaitUntilTerminated, Code);
    SetPath(False);
  end;
  if CurUninstallStep = usPostUninstall then
    if SuppressibleMsgBox(CustomMessage('RemoveData'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES then begin
      DelTree(ExpandConstant('{#ConfigFolder}'), True, True, True);
      DelTree(ExpandConstant('{localappdata}\{#AppName}'), True, True, True);
    end;
end;
