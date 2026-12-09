using Syphon.App.Tests;

// (no args)      logic tests
// --window <dir> drive the real window on sample data, check it and save renders
// --live <dir>   drive the real window against the real engine and a local test server
// --main <dir>   render the real main window on the real engine (temporary data) and save the pages
// --demo         open the window on sample data to try by hand
return args.FirstOrDefault() switch
{
    "--window" => WindowHarness.Check(args[1]),
    "--live" => WindowHarness.Live(args[1]),
    "--dialogs" => WindowHarness.DialogShots(args[1]),
    "--spotify-use" => WindowHarness.SpotifyUseFlow(args[1], args[2]),
    "--spotify" => WindowHarness.SpotifyShots(args[1], args[2]),
    "--main" => WindowHarness.MainWindowShots(args[1]),
    "--demo" => WindowHarness.Demo(),
    _ => FloatingTransferListTests.Run()
};
