// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

// What becomes of a build whose files cannot be put in place. Run with `dotnet run tests/OutputFolder.cs`.
#:project ../cli/pvb.csproj
#:property AllowUnsafeBlocks=true
#:property InvariantGlobalization=true

using System.Text;
using Mutagen.Bethesda.Plugins;
using Pvb;

const string Mesh = @"meshes\precombined\00000001_0001_oc.nif";
var plugin = ModKey.FromFileName("Test.esp");
var failed = 0;

Test("a file that is in the way loses nothing", folder =>
{
    Build(folder, "old", null);
    // a move onto a folder fails on every system, as one onto an open file does on Windows
    var blocked = Path.Combine(folder, "Test.cdx");
    File.Delete(blocked);
    Directory.CreateDirectory(blocked);
    Same("the file is named", true, Throws(() => Build(folder, "new", null)).Contains("Test.cdx"));
    Same("the plugin in place", "old", File.ReadAllText(Path.Combine(folder, "Test.esp")));
    Same("the archive in place", "old", Packed(folder));

    Directory.Delete(blocked);
    Build(folder, null, "new");
    Same("the plugin after going on", "again", File.ReadAllText(Path.Combine(folder, "Test.esp")));
    Same("the archive after going on", "new", Packed(folder));
    Same("the index after going on", "new", File.ReadAllText(Path.Combine(folder, "Test.cdx")));
});

Test("the archive for the PS4 has its meshes and the same tomes", folder =>
{
    const string Tome = @"vis\fallout4.esm\00000001.uvd";
    const string Other = @"meshes\precombined\00000002_0001_oc.nif";
    var ps4 = Path.Combine(folder, OutputFolder.Ps4ArchiveOf(plugin));
    OutputFolder Run(bool forPs4, (string, string)[] files, params string[] kept)
    {
        using var output = new OutputFolder(folder, plugin, fresh: false, forPs4);
        foreach (var (file, text) in files)
        {
            output.Write(file, Encoding.UTF8.GetBytes(text));
        }
        foreach (var file in kept)
        {
            using var was = output.ReadOld(file);
            Same($"{file} is there to be kept", true, was is not null);
        }
        output.Stage(kept);
        output.Place("Test.esp");
        return output;
    }
    var pc = Path.Combine(folder, OutputFolder.ArchiveOf(plugin));

    Same("none lack one", 0, Run(true, [(Mesh, "pc"), ($@"ps4\{Mesh}", "ps4"), (Tome, "tome")]).LackingPs4);
    Same("the PC's", $"{Mesh}=pc {Tome}=tome", All(pc));
    Same("the PS4's", $"{Mesh}=ps4 {Tome}=tome", All(ps4));

    Run(true, [(Mesh, "pc 2"), ($@"ps4\{Mesh}", "ps4 2")], Tome);
    Same("the PS4's with a tome that is kept", $"{Mesh}=ps4 2 {Tome}=tome", All(ps4));
    Run(true, [(Tome, "tome 2")], Mesh, $@"ps4\{Mesh}");
    Same("the PC's with a mesh that is kept", $"{Mesh}=pc 2 {Tome}=tome 2", All(pc));
    Same("the PS4's with a mesh that is kept", $"{Mesh}=ps4 2 {Tome}=tome 2", All(ps4));

    Same("removed by a build without", true, Run(false, [(Other, "pc")]).RemovedPs4);
    Same("it is gone", false, File.Exists(ps4));
    Same("meshes of builds without", 2, Run(true, [(Tome, "tome 3")]).LackingPs4);
});

if (OperatingSystem.IsWindows())
{
    Test("so does one that another program has open", folder =>
    {
        Build(folder, "old", null);
        using (File.Open(Path.Combine(folder, "Test - Main.ba2"), FileMode.Open, FileAccess.Read, FileShare.Read))
        {
            Same("the file is named", true, Throws(() => Build(folder, "new", null)).Contains("Test - Main.ba2"));
        }
        Build(folder, null, "new");
        Same("the archive after going on", "new", Packed(folder));
    });
}

return failed;

// a run that writes `text`, or one that goes on from a run that wrote `left`
void Build(string folder, string? text, string? left)
{
    using var output = new OutputFolder(folder, plugin, fresh: false);
    Same("goes on from another", left is not null, output.HasProgress);
    var kept = new List<string>();
    if (text is not null)
    {
        output.Write(Mesh, Encoding.UTF8.GetBytes(text));
        output.Write("Test.cdx", Encoding.UTF8.GetBytes(text));
        output.Note("a note"u8);
    }
    else
    {
        using (var was = output.ReadOld(Mesh))
        {
            Same("the mesh left", left, was is null ? null : Text(was));
        }
        kept.AddRange([Mesh, "Test.cdx"]);
    }
    File.WriteAllText(output.ToWrite(plugin.FileName), text ?? "again");
    output.Stage(kept);
    output.Place(plugin.FileName);
    Same("nothing is left waiting", false, output.HasProgress);
}

string All(string path)
{
    using var archive = new Ba2(path);
    return string.Join(' ', archive.Files.Select(f =>
    {
        using var file = archive.Read(f);
        return $"{f.Path}={Text(file)}";
    }));
}

string Packed(string folder)
{
    using var archive = new Ba2(Path.Combine(folder, OutputFolder.ArchiveOf(plugin)));
    using var file = archive.Read(archive.Files.Single());
    return Text(file);
}

unsafe string Text(Lent file) => Encoding.UTF8.GetString((byte*)file.Ptr, (int)file.Len);

string Throws(Action act)
{
    try
    {
        act();
        return "nothing thrown";
    }
    catch (PvbException e)
    {
        return e.Message;
    }
}

void Same<T>(string what, T want, T got)
{
    if (!EqualityComparer<T>.Default.Equals(want, got))
    {
        failed = 1;
        Console.WriteLine($"  {what}: want {want}, got {got}");
    }
}

void Test(string name, Action<string> test)
{
    var folder = Directory.CreateTempSubdirectory("pvb-test-").FullName;
    try
    {
        Console.WriteLine(name);
        test(folder);
    }
    catch (Exception e)
    {
        failed = 1;
        Console.WriteLine($"  {e}");
    }
    finally
    {
        Directory.Delete(folder, recursive: true);
    }
}
