// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

// What a build does about the clusters around the ones it builds. Run with `dotnet run tests/Neighbours.cs`.
#:project ../cli/pvb.csproj
#:property AllowUnsafeBlocks=true
#:property InvariantGlobalization=true

using Mutagen.Bethesda;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Noggog;
using Pvb;

const int NoPrevis = 0x80;
var failed = 0;
var mod = new Fallout4Mod(ModKey.FromFileName("Test.esm"), Fallout4Release.Fallout4);
var land = mod.Worldspaces.AddNew("Land");
var other = new Fallout4Mod(ModKey.FromFileName("Other.esm"), Fallout4Release.Fallout4);
var overLand = new Worldspace(land.FormKey, Fallout4Release.Fallout4) { EditorID = "Land" };
other.Worldspaces.Add(overLand);
var (cells, more) = (Block(land), Block(overLand));
// five clusters by three; that at 3,3 is marked No Previs, that at 3,-3 has none, and that at 0,-3 is of the other plugin
for (var x = -7; x <= 7; x++)
{
    for (var y = -4; y <= 4; y++)
    {
        var centre = Selection.CentreOf((x, y));
        var (of, to) = centre == (0, -3) ? (other, more) : (mod, cells);
        var cell = new Cell(of) { Grid = new CellGrid { Point = new P2Int(x, y) }, PreCombinedFilesTimestamp = 1, PreVisFilesTimestamp = centre == (3, -3) ? null : (ushort)1 };
        cell.MajorRecordFlagsRaw |= centre == (3, 3) ? NoPrevis : 0;
        to.Items.Add(cell);
    }
}
var world = new World([mod, other]);
var middle = cells.Items.First(c => c.Grid!.Point == new P2Int(1, 1)).FormKey;

Built("one inside", (0, 0), [(-3, -3), (-3, 0), (-3, 3), (0, -3), (0, 3), (3, 0)], "--worldspace", "Land", "--cluster", "0,0");
Built("one by its cell", (0, 0), [(-3, -3), (-3, 0), (-3, 3), (0, -3), (0, 3), (3, 0)], "--cell", middle.ToString());
Built("one at the edge of the world", (6, 0), [(3, 0), (6, -3), (6, 3)], "--worldspace", "Land", "--cluster", "6,0");
Built("one at a corner of it", (-6, 3), [(-6, 0), (-3, 0), (-3, 3)], "--worldspace", "Land", "--cluster", "-6,3");
Built("one of another plugin", (0, -3), [(-3, -3), (-3, 0), (0, 0), (3, 0)], "--only-plugin", "Other.esm");
try
{
    Of("--only-plugin", "Other.esm", "--only-plugin", "Absent.esp");
    failed = 1;
    Console.WriteLine("  a plugin that is not loaded: want an error, got none");
}
catch (PvbException e) when (e.Message.EndsWith(": Absent.esp"))
{
}

var broken = Selection.Of(world, Arguments.Parse(["--only-broken"]), new HashSet<FormKey> { middle });
Same("named, one that is broken", [(-3, -3), (-3, 0), (-3, 3), (0, -3), (0, 3), (3, 0)], Named(broken));
Same("named, a full build", [], Named(Of()));
Same("built, a full build with --around", Of().Clusters.Select(c => c.Centre), Of("--around").Clusters.Select(c => c.Centre));
Same("named, the meshes kept", [], Named(Of("--worldspace", "Land", "--cluster", "0,0", "--no-precombine")));
Same("named, without previs", [(-3, -3), (-3, 0), (-3, 3), (0, -3), (0, 3), (3, 0)], Named(Of("--worldspace", "Land", "--cluster", "0,0", "--no-previs")));
Same("named, a check", [], Named(Of("--worldspace", "Land", "--cluster", "0,0", "--check")));
return failed;

static WorldspaceSubBlock Block(Worldspace of)
{
    var block = new WorldspaceSubBlock { GroupType = GroupTypeEnum.ExteriorCellSubBlock };
    of.SubCells.Add(new WorldspaceBlock { GroupType = GroupTypeEnum.ExteriorCellBlock, Items = { block } });
    return block;
}

Selection Of(params string[] args) => Selection.Of(world, Arguments.Parse(args), null);

List<(int, int)> Named(Selection selection) => selection.LeftOut.Where(l => l.Contains("next to those built"))
    .SelectMany(l => l[(l.LastIndexOf(": ") + 2)..].Split(", ")).Select(n => n.Split(' ', ',')).Select(n => (int.Parse(n[1]), int.Parse(n[2]))).ToList();

void Built(string what, (int, int) one, (int, int)[] around, params string[] args)
{
    var alone = Of(args);
    Same($"built, {what}", [one], alone.Clusters.Select(c => c.Centre));
    Same($"named, {what}", around, Named(alone));
    var all = Of([.. args, "--around"]);
    IEnumerable<(int, int)> With(Func<Choice, bool> made) => all.Cells().Where(made).Select(c => Selection.CentreOf(c.Cell.Grid)).Distinct();
    Same($"named with --around, {what}", [], Named(all));
    Same($"combined with --around, {what}", [one], With(c => c.Precombine));
    Same($"given a tome with --around, {what}", [one, .. around], With(c => c.Previs));
}

void Same(string what, IEnumerable<(int, int)> want, IEnumerable<(int, int)> got)
{
    if (!want.Order().SequenceEqual(got.Order()))
    {
        failed = 1;
        Console.WriteLine($"  {what}: want {string.Join(' ', want)}, got {string.Join(' ', got)}");
    }
}
