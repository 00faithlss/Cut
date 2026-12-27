[Setup]
AppId=CutClipper
AppName=Cut
AppVersion={#AppVersion}
AppPublisher=00faithlss
AppPublisherURL=https://github.com/00faithlss/Cut
AppMutex=Local\CutClipper.Instancia,Local\CutClipper.Editor
DefaultDirName={localappdata}\Programs\Cut
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
; Windows 10 1809 (LTSC 2019) or later. Cut no longer needs WebView2.
MinVersion=10.0.17763
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
CloseApplications=no
SetupIconFile=cut.ico
WizardSmallImageFile={#BuildDirectory}\cut-header.bmp
WizardImageFile={#BuildDirectory}\cut-panel.bmp
LicenseFile=..\..\LICENSE
UninstallDisplayIcon={app}\Cut.exe
VersionInfoVersion={#AppVersion}
OutputBaseFilename=Cut-{#AppVersion}-Setup-x64
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Languages]
; If Windows is in neither language, Setup uses the first one, like the app.
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"

[Messages]
spanish.SelectLanguageTitle=Idioma del instalador
spanish.SelectLanguageLabel=Elige el idioma del instalador.
spanish.WizardLicense=Licencia de Cut
spanish.LicenseLabel=Licencia Pública General de GNU, versión 3 (GPL-3.0).
spanish.LicenseLabel3=Lee la licencia de Cut y selecciona «Acepto la licencia» para continuar.
spanish.LicenseAccepted=&Acepto la licencia
spanish.LicenseNotAccepted=&No acepto la licencia
spanish.WizardSelectDir=Carpeta de instalación
spanish.SelectDirDesc=Elige dónde instalar Cut.
spanish.SelectDirLabel3=Cut se instalará en esta carpeta.
spanish.SelectDirBrowseLabel=Pulsa «Siguiente» para continuar o «Examinar» para elegir otra carpeta.
spanish.WizardSelectTasks=Acceso directo
spanish.SelectTasksDesc=Elige cómo abrir Cut.
spanish.SelectTasksLabel2=Cut estará disponible en el menú Inicio. También puedes añadir un acceso directo al escritorio.
spanish.WizardReady=Todo listo para instalar Cut
spanish.ReadyLabel1=Revisa tus opciones antes de continuar.
spanish.ReadyLabel2a=Pulsa «Instalar» para continuar o «Atrás» para cambiar tus opciones.
spanish.ReadyLabel2b=Pulsa «Instalar» para continuar.
spanish.ReadyMemoDir=Carpeta de instalación:
spanish.ReadyMemoTasks=Acceso directo:
spanish.WizardInstalling=Instalando Cut
spanish.InstallingLabel=Espera mientras se copian los archivos de Cut.
spanish.FinishedHeadingLabel=Cut ya está instalado
spanish.FinishedLabel=Puedes abrir Cut ahora o buscarlo en el menú Inicio.
spanish.FinishedLabelNoIcons=Puedes abrir Cut desde la carpeta de instalación.
spanish.ClickFinish=Pulsa «Finalizar» para cerrar el instalador.
spanish.SetupAppRunningError=Cut está abierto.%n%nCierra Cut Editor si lo estás usando y elige «Salir de Cut» en el icono de la bandeja. Después pulsa «Aceptar» para continuar.
spanish.UninstallAppRunningError=Cut está abierto.%n%nCierra Cut Editor si lo estás usando y elige «Salir de Cut» en el icono de la bandeja. Después pulsa «Aceptar» para continuar.
spanish.ExitSetupMessage=Cut todavía no está instalado.%n%nPuedes volver a abrir el instalador cuando quieras.%n%n¿Quieres salir?
spanish.ConfirmUninstall=¿Quieres desinstalar Cut?%n%nTus clips, pantallazos y ajustes se quedan en este PC.
english.WizardLicense=Cut license
english.LicenseLabel=GNU General Public License, version 3 (GPL-3.0).
english.LicenseLabel3=Read the Cut license and select “I accept the license” to continue.
english.LicenseAccepted=I &accept the license
english.LicenseNotAccepted=I &do not accept the license
english.WizardSelectDir=Install folder
english.SelectDirDesc=Choose where to install Cut.
english.SelectDirLabel3=Cut will be installed in this folder.
english.SelectDirBrowseLabel=Click “Next” to continue or “Browse” to choose another folder.
english.WizardSelectTasks=Shortcut
english.SelectTasksDesc=Choose how to open Cut.
english.SelectTasksLabel2=Cut will be available in the Start menu. You can also add a desktop shortcut.
english.WizardReady=Ready to install Cut
english.ReadyLabel1=Review your options before continuing.
english.ReadyLabel2a=Click “Install” to continue or “Back” to change your options.
english.ReadyLabel2b=Click “Install” to continue.
english.ReadyMemoDir=Install folder:
english.ReadyMemoTasks=Shortcut:
english.WizardInstalling=Installing Cut
english.InstallingLabel=Please wait while the Cut files are copied.
english.FinishedHeadingLabel=Cut is installed
english.FinishedLabel=You can open Cut now or find it in the Start menu.
english.FinishedLabelNoIcons=You can open Cut from the install folder.
english.ClickFinish=Click “Finish” to close the installer.
english.SetupAppRunningError=Cut is open.%n%nClose Cut Editor if you’re using it, then choose “Quit Cut” from the tray icon. Click “OK” to continue.
english.UninstallAppRunningError=Cut is open.%n%nClose Cut Editor if you’re using it, then choose “Quit Cut” from the tray icon. Click “OK” to continue.
english.ExitSetupMessage=Cut isn’t installed yet.%n%nYou can open the installer again at any time.%n%nDo you want to exit?
english.ConfirmUninstall=Do you want to uninstall Cut?%n%nYour clips, screenshots, and settings will stay on this PC.

[CustomMessages]
spanish.LaunchCut=Abrir Cut
english.LaunchCut=Open Cut

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[InstallDelete]
; Left over by the WebView2 interface (0.2.x).
Type: files; Name: "{app}\WebView2Loader.dll"

[Files]
Source: "{#BuildDirectory}\Cut.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "cut.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\..\assets\licenses\*-LICENSE.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Cut"; Filename: "{app}\Cut.exe"; WorkingDir: "{app}"
Name: "{autodesktop}\Cut"; Filename: "{app}\Cut.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\Cut.exe"; Description: "{cm:LaunchCut}"; Flags: postinstall nowait skipifsilent

[Code]
const
  StartupKey = 'Software\Microsoft\Windows\CurrentVersion\Run';

{ Cut follows the Windows language. On a first install, keep the language chosen in Setup
  when it is a different one. Existing preferences are never touched. }
procedure CurStepChanged(CurStep: TSetupStep);
var
  Preferences, WindowsLanguage: String;
begin
  if (CurStep <> ssPostInstall) or WizardSilent then
    Exit;

  Preferences := ExpandConstant('{localappdata}\CutClipper\apariencia.json');
  if (GetUILanguage and $3FF) = $0A then
    WindowsLanguage := 'spanish'
  else
    WindowsLanguage := 'english';
  if (ActiveLanguage <> WindowsLanguage) and not FileExists(Preferences) and
    ForceDirectories(ExtractFileDir(Preferences)) then
    SaveStringToFile(Preferences, '{"language":"' + ActiveLanguage + '"}', False);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  StartupCommand: String;
begin
  if CurUninstallStep <> usPostUninstall then
    Exit;

  if RegQueryStringValue(HKCU, StartupKey, 'Cut', StartupCommand) and
    ((CompareText(StartupCommand, '"' + ExpandConstant('{app}\Cut.exe') + '"') = 0) or
     (CompareText(StartupCommand, '"' + ExpandConstant('{app}\Cut.exe') + '" --segundo-plano') = 0)) then
    RegDeleteValue(HKCU, StartupKey, 'Cut');
end;
