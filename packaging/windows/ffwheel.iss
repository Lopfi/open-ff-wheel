; Inno Setup script for the Open-FF-Wheel companion app.
; Built by .github/workflows/release.yml:  iscc /DAppVersion=x.y.z /DSrcDir=dist packaging\windows\ffwheel.iss

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SrcDir
  #define SrcDir "..\..\dist"
#endif

[Setup]
AppId={{6F1E0C2A-3D44-4C7B-9A4E-0FFB0E15A002}
AppName=Open-FF-Wheel
AppVersion={#AppVersion}
AppPublisher=Open-FF-Wheel contributors
AppPublisherURL=https://github.com/Lopfi/open-ff-wheel
DefaultDirName={autopf}\Open-FF-Wheel
DefaultGroupName=Open-FF-Wheel
OutputBaseFilename=ffwheel-app-{#AppVersion}-windows-x86_64-setup
SetupIconFile=..\icons\ffwheel.ico
UninstallDisplayIcon={app}\ffwheel-app.exe
LicenseFile=..\..\LICENSE
Compression=lzma2
SolidCompression=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Files]
Source: "{#SrcDir}\ffwheel-app.exe"; DestDir: "{app}"
Source: "{#SrcDir}\ffwheel.exe"; DestDir: "{app}"
Source: "..\..\LICENSE"; DestDir: "{app}"

[Icons]
Name: "{group}\Open-FF-Wheel"; Filename: "{app}\ffwheel-app.exe"
Name: "{autodesktop}\Open-FF-Wheel"; Filename: "{app}\ffwheel-app.exe"; Tasks: desktopicon

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked
