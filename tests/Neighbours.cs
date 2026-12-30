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
var cells = new WorldspaceSubBlock { GroupType = GroupTypeEnum.ExteriorCellSubBlock };
land.SubCells.Add(new WorldspaceBlock { GroupType = GroupTypeEnum.ExteriorCellBlock, Items = { cells } });
// five clusters by three; that at 3,3 is marked No Previs, that at 3,-3 has none, and there is none at 0,-3
for (var x = -7; x <= 7; x++)
{
    for (var y = -4; y <= 4; y++)
    {
        var centre = Selection.CentreOf((x, y));
        if (centre != (0, -3))
        {
            var cell = new Cell(mod) { Grid = new CellGrid { Point = new P2Int(x, y) }, PreCombinedFilesTimestamp = 1, PreVisFilesTimestamp = centre == (3, -3) ? null : (ushort)1 };
            cell.MajorRecordFlagsRaw |= centre == (3, 3) ? NoPrevis : 0;
            cells.Items.Add(cell);
        }
    }
}
var world = new World([mod]);
(int X, int Y)[] around = [(-3, -3), (-3, 0), (-3, 3), (0, 3), (3, 0)];

var one = Of("--cluster", "0,0");
Same("built", [(0, 0)], one.Clusters.Select(c => c.Centre));
Same("warned of", around.Length, Warned(one));
Same("warned of, with the meshes kept", 0, Warned(Of("--cluster", "0,0", "--no-precombine")));
Same("warned of, with all built", 0, Warned(Of()));

var more = Of("--cluster", "0,0", "--around");
Same("built with those around", [(0, 0), .. around], more.Clusters.Select(c => c.Centre));
Same("combined", [(0, 0)], more.Cells().Where(c => c.Precombine).Select(c => Selection.CentreOf(c.Cell.Grid)).Distinct());
Same("given a tome", [(0, 0), .. around], more.Cells().Where(c => c.Previs).Select(c => Selection.CentreOf(c.Cell.Grid)).Distinct());
Same("warned of, with those around", 0, Warned(more));
return failed;

Selection Of(params string[] args) => Selection.Of(world, Arguments.Parse(["--worldspace", "Land", .. args]), null);

int Warned(Selection selection) => selection.LeftOut.Where(l => l.Contains("around those built")).Sum(l => l[l.LastIndexOf(':')..].Split(", ").Length);

void Same<T>(string what, T want, T got)
{
    if (want is IEnumerable<(int, int)> w && got is IEnumerable<(int, int)> g ? !w.Order().SequenceEqual(g.Order()) : !Equals(want, got))
    {
        failed = 1;
        Console.WriteLine($"  {what}: want {Text(want)}, got {Text(got)}");
    }
}

static string Text<T>(T value) => value is IEnumerable<(int, int)> list ? string.Join(' ', list) : $"{value}";
