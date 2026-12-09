using Syphon.App.Tests;

// (no args)      logic tests
// --window <dir> drive the real window on sample data, check it and save renders
// --live <dir>   drive the real window against the real engine and a local test server
// --demo         open the window on sample data to try by hand
return args.FirstOrDefault() switch
{
    "--window" => WindowHarness.Check(args[1]),
    "--live" => WindowHarness.Live(args[1]),
    "--demo" => WindowHarness.Demo(),
    _ => FloatingTransferListTests.Run()
};
