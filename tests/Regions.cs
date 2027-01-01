// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

// How finely the game asks the previs of a cell. Run with `dotnet run tests/Regions.cs`.
#:project ../cli/pvb.csproj
#:property AllowUnsafeBlocks=true
#:property InvariantGlobalization=true

using System.Buffers.Binary;
using System.IO.Compression;
using System.Text;
using Mutagen.Bethesda;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Mutagen.Bethesda.Plugins.Records;
using Noggog;
using Pvb;

const uint Here = 0x800, Elsewhere = 0x801;
const uint Deleted = 0x20, Compressed = 0x40000;
var failed = 0;
var folder = Directory.CreateTempSubdirectory("pvb-regions").FullName;
var (first, second) = (Directory.CreateDirectory(Path.Combine(folder, "data")).FullName, Directory.CreateDirectory(Path.Combine(folder, "over")).FullName);
var (low, high) = (ModKey.FromFileName("Low.esm"), ModKey.FromFileName("High.esp"));

try
{
    File.WriteAllBytes(Path.Combine(first, "Low.esm"), Plugin(
        Region(1, 0, Here, true, 2048), Region(2, 0, Here, true, 4096), Region(3, 0, Here, false, 4096), Region(4, 0, Elsewhere, true, 4096),
        Region(5, Compressed, null, true, 2048), Region(6, 0, Here, true, 4096), Region(7, 0, Here, true, 4096), Region(8, 0, Here, true, 100), Region(9, 0, Here, true, null)));
    // the folder laid over has the same plugin's newer file
    File.WriteAllBytes(Path.Combine(first, "High.esp"), Plugin(Region(6, 0, Here, true, 4096)));
    File.WriteAllBytes(Path.Combine(second, "High.esp"), Plugin(Region(6, 0, Here, true, 1024), Region(7, Deleted, Here, true, 4096)));

    Same("no regions", 768, Of());
    Same("one", 2048, Of(1));
    Same("the largest", 4096, Of(1, 2));
    Same("without an area", 768, Of(3));
    Same("of another world", 768, Of(4));
    Same("of no world, compressed", 2048, Of(5));
    Same("changed by a later plugin", 1024, Of(6));
    Same("deleted by one", 768, Of(7));
    Same("less than the default", 768, Of(8));
    Same("without a distance", 768, Of(9));
    Same("of no plugin", 768, Of(99));
}
finally
{
    Directory.Delete(folder, recursive: true);
}
return failed;

float Of(params uint[] regions)
{
    var mods = new[] { low, high }.Select(k => new Fallout4Mod(k, Fallout4Release.Fallout4)).ToList();
    mods[1].ModHeader.MasterReferences.Add(new MasterReference { Master = low });
    var cell = new Cell(new FormKey(low, 0x900), Fallout4Release.Fallout4) { Grid = new CellGrid { Point = new P2Int(0, 0) }, Regions = [.. regions.Select(r => new FormKey(low, r).ToLink<IRegionGetter>())] };
    var world = new Worldspace(new FormKey(low, Here), Fallout4Release.Fallout4);
    world.SubCells.Add(new WorldspaceBlock { Items = [new WorldspaceSubBlock { Items = [cell] }] });
    mods[0].Worldspaces.Add(world);
    var all = new World(mods);
    return new Regions(all, new Install(first, [first], null, second).Plugins).Of(all.Worldspaces[world.FormKey].Cells[(0, 0)]);
}

// a header, a group that is not read, and one of regions
byte[] Plugin(params byte[][] regions) => [.. Record("TES4", 0, 0, []), .. Group("STAT", Record("STAT", 0x50, 0, Field("EDID", [0]))), .. Group("REGN", regions)];

byte[] Region(uint id, uint flags, uint? world, bool area, float? distance)
{
    byte[] fields = [.. world is { } w ? Field("WNAM", Number(w)) : [], .. area ? [.. Field("RPLI", new byte[4]), .. Field("RPLD", new byte[8])] : Array.Empty<byte>(), .. distance is { } d ? Field("ANAM", Number(BitConverter.SingleToUInt32Bits(d))) : []];
    if ((flags & Compressed) != 0)
    {
        using var to = new MemoryStream();
        using (var packed = new ZLibStream(to, CompressionMode.Compress, leaveOpen: true))
        {
            packed.Write(fields);
        }
        fields = [.. Number((uint)fields.Length), .. to.ToArray()];
    }
    return Record("REGN", id, flags, fields);
}

byte[] Group(string of, params byte[][] records)
{
    var all = records.SelectMany(r => r).ToArray();
    return [.. Encoding.ASCII.GetBytes("GRUP"), .. Number((uint)all.Length + 24), .. Encoding.ASCII.GetBytes(of), .. new byte[12], .. all];
}

byte[] Record(string type, uint id, uint flags, byte[] fields) => [.. Encoding.ASCII.GetBytes(type), .. Number((uint)fields.Length), .. Number(flags), .. Number(id), .. new byte[8], .. fields];

byte[] Field(string type, byte[] content) => [.. Encoding.ASCII.GetBytes(type), (byte)content.Length, 0, .. content];

byte[] Number(uint n)
{
    var bytes = new byte[4];
    BinaryPrimitives.WriteUInt32LittleEndian(bytes, n);
    return bytes;
}

void Same<T>(string what, T want, T got)
{
    if (!EqualityComparer<T>.Default.Equals(want, got))
    {
        failed = 1;
        Console.WriteLine($"{what}: want {want}, got {got}");
    }
}
