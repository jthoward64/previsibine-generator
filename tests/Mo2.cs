// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

// What is read of an instance of Mod Organizer 2. Run with `dotnet run tests/Mo2.cs`.
#:project ../cli/pvb.csproj
#:property AllowUnsafeBlocks=true
#:property InvariantGlobalization=true

using System.Text;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Pvb;

var failed = 0;
var top = Directory.CreateTempSubdirectory("pvb-mo2").FullName;
try
{
    string At(string path) => Path.Combine(top, path.Replace('/', Path.DirectorySeparatorChar));
    string Put(string path, string text = "")
    {
        Directory.CreateDirectory(Path.GetDirectoryName(At(path))!);
        File.WriteAllText(At(path), text);
        return At(path);
    }
    void Plugin(string path) => new Fallout4Mod(ModKey.FromFileName(Path.GetFileName(path)), Fallout4Release.Fallout4).BeginWrite
        .ToPath(Put(path)).WithNoLoadOrder().WithExplicitOverridingMasterList([]).Write();
    // as Mod Organizer 2 writes a path, under Wine where this is no Windows
    string Written(string path) => (OperatingSystem.IsWindows() ? At(path) : $"Z:{At(path)}").Replace('/', '\\').Replace(@"\", @"\\");
    string Read(Install install, string path)
    {
        using var files = new AssetFiles(install, [.. install.Plugins.Keys], new Installed([], []));
        using var lent = files.Read(path);
        unsafe
        {
            return lent is null ? "none" : Encoding.UTF8.GetString(lent.Ptr, (int)lent.Len);
        }
    }
    string Names(Install install) => string.Join(' ', install.Folders.Select(f => Path.GetRelativePath(top, f).Replace('\\', '/')));

    Plugin("game/data/Fallout4.esm");
    Plugin("game/data/Stock.esp");
    Put("game/data/meshes/a.nif", "game");
    Plugin("MO2/mods/Low/Mod.esp");
    Put("MO2/mods/Low/meshes/a.nif", "low");
    Put("MO2/mods/Low/meshes/b.nif", "low");
    Put("MO2/mods/Low/meshes/c.nif", "low");
    Put("MO2/mods/high/Meshes/A.nif", "high");
    Put("MO2/mods/high/meshes/b.nif.mohidden", "high");
    Put("MO2/mods/Off/meshes/a.nif", "off");
    Put("MO2/mods/Low_backup2/meshes/a.nif", "backup");
    Put("MO2/mods/Things_separator/meta.ini");
    Plugin("MO2/mods/Spare/Spare.esp");
    Put("MO2/overwrite/meshes/c.nif", "overwrite");
    Put("MO2/profiles/Main/modlist.txt", "# by Mod Organizer 2\n+High\n+Things_separator\n-Off\n+Low_backup2\n+Absent\n+Low\n+Spare\n*DLC: Automatron\n");
    Put("MO2/profiles/Main/plugins.txt", "# by Mod Organizer 2\n*Mod.esp\nSpare.esp\n*Stock.esp\n");
    Put("MO2/profiles/Bare/modlist.txt");
    Put("MO2/profiles/Bare/plugins.txt");
    Directory.CreateDirectory(At("MO2/profiles/No profile"));
    var ini = Put("MO2/ModOrganizer.ini", $"[General]\ngameName=Fallout 4\ngamePath=@ByteArray({Written("game")})\nselected_profile=@ByteArray(Main)\n");

    var instance = new Mo2(ini);
    Same("the last used profile is first", "Main Bare", string.Join(' ', instance.Profiles));
    var main = instance.Install(null);
    Same("folders by priority", "game/data MO2/mods/Spare MO2/mods/Low MO2/mods/high MO2/overwrite", Names(main));
    Same("of another profile, and by the folder of the instance", "game/data MO2/overwrite", Names(new Mo2(At("MO2")).Install("bare")));
    Same("a mod over others", "high", Read(main, @"meshes\a.nif"));
    Same("a hidden file wins over none", "low", Read(main, @"meshes\b.nif"));
    Same("overwrite over mods", "overwrite", Read(main, @"meshes\c.nif"));
    Same("with a folder laid over", "off", Read(instance.Install("Main", At("MO2/mods/Off")), @"meshes\a.nif"));
    var (mods, _, all) = LoadOrder.Open(main, null);
    Same("the load order", "Fallout4.esm Mod.esp -Spare.esp Stock.esp", string.Join(' ', all.Select(l => $"{(l.Active ? "" : "-")}{l.Plugin}")));
    mods.ForEach(m => m.Dispose());
    Same("no such profile", true, Throws(() => instance.Install("Other")).Contains("only Main, Bare"));

    var apart = Put("apart/ModOrganizer.ini", $"[General]\ngameName=Fallout 4\ngamePath=@ByteArray({Written("game")})\n[Settings]\nbase_directory={Written("base")}\nmod_directory=%BASE_DIR%/staging\noverwrite_directory=\"{Written("MO2/overwrite")}\"\n");
    Put("base/staging/One/x.txt");
    Put("base/profiles/P/modlist.txt", "+One\n");
    Put("base/profiles/P/plugins.txt");
    Same("folders set apart", "game/data base/staging/One MO2/overwrite", Names(new Mo2(apart).Install(null)));

    Same("another game", true, Throws(() => new Mo2(Put("other/ModOrganizer.ini", "[General]\ngameName=Skyrim Special Edition\n"))).Contains("is for Skyrim"));
    Same("never started", true, Throws(() => new Mo2(Put("new/ModOrganizer.ini", "[Settings]\n"))).Contains("no gameName"));
    if (!OperatingSystem.IsWindows())
    {
        Same("a drive outside a prefix", true, Throws(() => new Mo2(Put("drive/ModOrganizer.ini", "[General]\ngameName=Fallout 4\ngamePath=D:\\\\Games\n"))).Contains("not in a Wine prefix"));
        Directory.CreateDirectory(At("pfx/drive_c"));
        Directory.CreateDirectory(At("pfx/dosdevices"));
        File.CreateSymbolicLink(At("pfx/dosdevices/d:"), At("game").Replace("/game", ""));
        var inside = Put("pfx/drive_c/MO2/ModOrganizer.ini", "[General]\ngameName=Fallout 4\ngamePath=@ByteArray(D:\\\\game)\n");
        Put("pfx/drive_c/MO2/profiles/P/modlist.txt");
        Put("pfx/drive_c/MO2/profiles/P/plugins.txt");
        Same("a drive of a prefix", "game", Read(new Mo2(inside).Install(null), @"meshes\a.nif"));
    }

    string Value(string raw) => new QtIni(["before=1", "[A]", $"k={raw}"]).Get("A/k") ?? "none";
    Same("bytes of UTF-8", "C:\\Spi\u00ebl", Value(@"@ByteArray(C:\\Spi\xc3\xabl)"));
    Same("quotes", "a, b ", Value("\"a, b \""));
    Same("escapes", "AB\t\"\\", Value(@"\x41\102\t\""\\"));
    Same("nothing", "none", Value(""));
    Same("before any section", "1", new QtIni(["before=1"]).Get("General/before"));
}
finally
{
    Directory.Delete(top, recursive: true);
}
return failed;

static string Throws(Action run)
{
    try
    {
        run();
        return "nothing thrown";
    }
    catch (PvbException e)
    {
        return e.Message;
    }
}

void Same<T>(string what, T want, T got)
{
    if (!Equals(want, got))
    {
        failed = 1;
        Console.WriteLine($"  {what}:\n    want {want}\n    got  {got}");
    }
}
