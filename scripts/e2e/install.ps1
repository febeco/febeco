$out="$env:USERPROFILE\fbc-e2e"; New-Item -ItemType Directory -Force $out | Out-Null
$p = Start-Process "$out\FebecoSetup-__VERSION__-x64.exe" -ArgumentList '/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART',"/LOG=$out\setup.log" -Wait -PassThru
"install_exit=$($p.ExitCode)" | Set-Content "$out\install.done"
