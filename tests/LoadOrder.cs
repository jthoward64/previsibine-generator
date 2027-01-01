// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

// Which plugins are loaded, and where those that are not stand. Run with `dotnet run tests/LoadOrder.cs`.
#:project ../cli/pvb.csproj
#:property AllowUnsafeBlocks=true
#:property InvariantGlobalization=true

using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Mutagen.Bethesda.Plugins.Records;
using Pvb;

var failed = 0;
var top = Directory.CreateTempSubdirectory("pvb-load-order").FullName;
try
{
    var data = Directory.CreateDirectory(Path.Combine(top, "Data")).FullName;
    Write("Fallout4.esm");
    Write("Club.esl");
    Write("Base.esm");
    Write("On.esp");
    Write("Off.esp", "Base.esm");
    Write("Last.esp");
    Write("Stray.esp");
    File.WriteAllText(Path.Combine(data, "Broken.esp"), "no plugin");
    File.WriteAllLines(Path.Combine(top, "Fallout4.ccc"), ["Club.esl", "Absent.esl"]);
    var listed = Path.Combine(top, "plugins.txt");
    File.WriteAllLines(listed, ["# a comment", "Base.esm", "*On.esp", "Off.esp", "Gone.esp", "Broken.esp", "*Last.esp"]);

    Same("with a plugins.txt", "Fallout4.esm Club.esl -Base.esm On.esp -Off.esp -Broken.esp Last.esp -Stray.esp", Of(listed));
    Same("one that is not enabled, with its master", "Fallout4.esm Club.esl Base.esm On.esp Off.esp -Broken.esp Last.esp -Stray.esp", Of(listed, "Off.esp"));
    Same("one the plugins.txt lacks", "Fallout4.esm Club.esl -Base.esm On.esp -Off.esp -Broken.esp Last.esp Stray.esp", Of(listed, "Stray.esp"));
    Same("one that is enabled, and one that is not there", Of(listed), Of(listed, "On.esp", "Absent.esp"));
    File.Delete(Path.Combine(data, "Broken.esp"));
    Same("without a plugins.txt", "Fallout4.esm Club.esl Base.esm Last.esp Off.esp On.esp Stray.esp", Of(null));

    void Write(string name, params string[] masters)
    {
        var mod = new Fallout4Mod(ModKey.FromFileName(name), Fallout4Release.Fallout4);
        mod.BeginWrite.ToPath(Path.Combine(data, name)).WithNoLoadOrder().WithExplicitOverridingMasterList(masters.Select(m => ModKey.FromFileName(m))).Write();
    }

    string Of(string? pluginsTxt, params string[] also)
    {
        var (mods, _, all) = LoadOrder.Open(new Install(data, [data], pluginsTxt), null, also.Select(a => ModKey.FromFileName(a)).ToHashSet());
        Same("loaded are those said to be", string.Join(' ', mods.Select(m => m.ModKey)), string.Join(' ', all.Where(l => l.Active).Select(l => l.Plugin)));
        mods.ForEach(m => m.Dispose());
        return string.Join(' ', all.Select(l => $"{(l.Active ? "" : "-")}{l.Plugin}"));
    }
}
finally
{
    Directory.Delete(top, recursive: true);
}
return failed;

void Same(string what, string want, string got)
{
    if (want != got)
    {
        failed = 1;
        Console.WriteLine($"  {what}:\n    want {want}\n    got  {got}");
    }
}
