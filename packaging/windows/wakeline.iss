; SPDX-License-Identifier: GPL-3.0-or-later
; Inno Setup script for the Windows installer (scripts/package-windows.ps1
; -Installer, which passes the defines below). Installs for the current user
; by default, so it needs no administrator; the dialog offers all users.
#ifndef AppVersion
  #define AppVersion "0.1.3"
#endif
#ifndef AppNumericVersion
  #define AppNumericVersion "0.1.3.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\dist\wakeline-windows"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\dist"
#endif
#ifndef OutputName
  #define OutputName "wakeline-setup"
#endif
#ifndef TargetArch
  #define TargetArch "x64"
#endif

[Setup]
AppName=Wakeline
AppVersion={#AppVersion}
AppVerName=Wakeline {#AppVersion}
; Fixed for good: upgrades and the uninstaller find the installation by it.
; (UUID v5 of https://github.com/jm2/wakeline.)
AppId={{9913E394-BEA0-5552-8AE9-E8A6545F389F}
VersionInfoVersion={#AppNumericVersion}
VersionInfoProductVersion={#AppNumericVersion}
VersionInfoTextVersion={#AppVersion}
VersionInfoProductTextVersion={#AppVersion}
VersionInfoProductName=Wakeline
VersionInfoDescription=Wakeline Setup
VersionInfoCopyright=The Wakeline authors; GNU GPL 3.0 or later
AppPublisher=The Wakeline authors
AppPublisherURL=https://github.com/jm2/wakeline
AppSupportURL=https://github.com/jm2/wakeline/issues
AppUpdatesURL=https://github.com/jm2/wakeline/releases
DefaultDirName={autopf}\Wakeline
DefaultGroupName=Wakeline
DisableProgramGroupPage=yes
UninstallDisplayIcon={app}\wakeline.exe
OutputDir={#OutputDir}
OutputBaseFilename={#OutputName}
Compression=lzma2/ultra64
SolidCompression=yes
SetupIconFile=..\..\assets\icon\wakeline.ico
LicenseFile=..\..\LICENSE
WizardStyle=modern
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
CloseApplications=yes
CloseApplicationsFilter=wakeline.exe,wakeline-server.exe
SetupLogging=yes
#if TargetArch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#elif TargetArch == "x64"
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#else
  #error Unsupported TargetArch; expected x64 or arm64
#endif

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Wakeline"; Filename: "{app}\wakeline.exe"
Name: "{autodesktop}\Wakeline"; Filename: "{app}\wakeline.exe"; Tasks: desktopicon

[Run]
; Per-machine installs already hold administrator privileges, so add Private/Domain
; inbound UDP rules for LAN hosting and discovery (per-user installs stay UAC-free
; and let Windows Defender Firewall prompt when LAN play is used).
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""Wakeline (LAN)"""; Flags: runhidden waituntilterminated; Check: IsAdminInstallMode
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall add rule name=""Wakeline (LAN)"" dir=in action=allow program=""{app}\wakeline.exe"" protocol=UDP profile=private,domain"; Flags: runhidden waituntilterminated; Check: IsAdminInstallMode
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""Wakeline Server (LAN)"""; Flags: runhidden waituntilterminated; Check: IsAdminInstallMode
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall add rule name=""Wakeline Server (LAN)"" dir=in action=allow program=""{app}\wakeline-server.exe"" protocol=UDP profile=private,domain"; Flags: runhidden waituntilterminated; Check: IsAdminInstallMode
Filename: "{app}\wakeline.exe"; Description: "{cm:LaunchProgram,Wakeline}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""Wakeline (LAN)"""; Flags: runhidden waituntilterminated; Check: IsAdminInstallMode; RunOnceId: "RemoveWakelineFirewall"
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""Wakeline Server (LAN)"""; Flags: runhidden waituntilterminated; Check: IsAdminInstallMode; RunOnceId: "RemoveWakelineServerFirewall"
