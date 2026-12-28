# Every file in the portable zip and the installer. This is the only list.
# {bin} is the release build folder, {assets} is crates\ram-app\assets and
# everything else is relative to the repository root. A listed file that does not
# exist fails the build.
@{
    # The window. The updater looks for the running program's name in the zip.
    App = 'suigin-app.exe'
    Icon = '{assets}\suigin.ico'
    Files = @(
        @{ Source = '{bin}\suigin-app.exe'; Name = 'suigin-app.exe' }
        @{ Source = '{bin}\suigin.exe'; Name = 'suigin.exe' }
        @{ Source = '{bin}\ram-browser-helper.exe'; Name = 'ram-browser-helper.exe' }
        # Does nothing until an administrator installs it from the app or a terminal.
        @{ Source = '{bin}\suigin-service.exe'; Name = 'suigin-service.exe' }
        @{ Source = 'LICENSE'; Name = 'LICENSE.txt' }
        @{ Source = 'packaging\NOTICE.txt'; Name = 'NOTICE.txt' }
        @{ Source = '{assets}\fonts\OFL.txt'; Name = 'licenses\HankenGrotesk-OFL.txt' }
    )
}
