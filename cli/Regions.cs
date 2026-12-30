// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Buffers.Binary;
using System.IO.Compression;
using System.Text;
using Mutagen.Bethesda.Plugins;

namespace Pvb;

/// <summary>The occlusion accuracy distances (ANAM) of a load order's regions. Mutagen reads only those that follow a region's
/// data, and many follow its areas.</summary>
public sealed class Regions
{
    /// <summary>fAccurateOcclusionThreshold where no region says more.</summary>
    public const float Default = 768;

    private const int Header = 24;
    private const uint Deleted = 0x20, Compressed = 0x40000;

    private readonly Dictionary<FormKey, (float Distance, FormKey? World)> _all = [];

    /// <param name="folders">Those the plugins are in, each laid over the ones before it.</param>
    public Regions(World world, IReadOnlyList<string> folders)
    {
        foreach (var mod in world.Mods)
        {
            var file = folders.Select(f => Path.Combine(f, mod.ModKey.FileName)).Last(File.Exists);
            LoadOrder.Guarded(mod.ModKey, () =>
            {
                using var from = File.OpenRead(file);
                Read(from, [.. mod.ModHeader.MasterReferences.Select(m => m.Master), mod.ModKey]);
                return true;
            });
        }
    }

    /// <summary>What the game asks the previs with while the player is in a cell.</summary>
    public float Of(CellVersions cell) =>
        (cell.Winner.Regions ?? []).Select(r => _all.TryGetValue(r.FormKey, out var region) && (region.World is null || region.World == cell.Worldspace?.Key) ? region.Distance : 0)
            .Append(Default).Max();

    private void Read(Stream from, IReadOnlyList<ModKey> masters)
    {
        var header = new byte[Header];
        while (from.ReadAtLeast(header, Header, throwOnEndOfStream: false) == Header)
        {
            // the size of a group counts its header, that of a record does not
            var group = Is(header, "GRUP");
            var size = BinaryPrimitives.ReadUInt32LittleEndian(header.AsSpan(4)) - (group ? Header : 0);
            if (group && Is(header.AsSpan(8), "REGN"))
            {
                var records = new byte[size];
                from.ReadExactly(records);
                Read(records, masters);
            }
            else
            {
                from.Seek(size, SeekOrigin.Current);
            }
        }
    }

    private void Read(ReadOnlySpan<byte> records, IReadOnlyList<ModKey> masters)
    {
        FormKey Key(uint id) => new(masters[Math.Min((int)(id >> 24), masters.Count - 1)], id & 0xFF_FFFF);
        for (var at = 0; at < records.Length;)
        {
            var size = (int)BinaryPrimitives.ReadUInt32LittleEndian(records[(at + 4)..]);
            var flags = BinaryPrimitives.ReadUInt32LittleEndian(records[(at + 8)..]);
            var key = Key(BinaryPrimitives.ReadUInt32LittleEndian(records[(at + 12)..]));
            var fields = records.Slice(at + Header, size);
            at += Header + size;
            _all.Remove(key);
            if ((flags & Deleted) == 0 && Region((flags & Compressed) == 0 ? fields : Unpacked(fields)) is { } region)
            {
                _all[key] = (region.Distance, region.World == 0 ? null : Key(region.World));
            }
        }
    }

    /// <summary>The distance and world of a region that has an area.</summary>
    private static (float Distance, uint World)? Region(ReadOnlySpan<byte> fields)
    {
        var (distance, world, area) = (0f, 0u, false);
        int? large = null;
        for (var at = 0; at < fields.Length;)
        {
            var size = large ?? BinaryPrimitives.ReadUInt16LittleEndian(fields[(at + 4)..]);
            var content = fields.Slice(at + 6, size);
            large = Is(fields[at..], "XXXX") ? BinaryPrimitives.ReadInt32LittleEndian(content) : null;
            if (Is(fields[at..], "ANAM"))
            {
                distance = BinaryPrimitives.ReadSingleLittleEndian(content);
            }
            else if (Is(fields[at..], "WNAM"))
            {
                world = BinaryPrimitives.ReadUInt32LittleEndian(content);
            }
            area |= Is(fields[at..], "RPLI");
            at += 6 + size;
        }
        return area ? (distance, world) : null;
    }

    private static byte[] Unpacked(ReadOnlySpan<byte> fields)
    {
        var unpacked = new byte[BinaryPrimitives.ReadUInt32LittleEndian(fields)];
        using var from = new ZLibStream(new MemoryStream(fields[4..].ToArray()), CompressionMode.Decompress);
        from.ReadExactly(unpacked);
        return unpacked;
    }

    private static bool Is(ReadOnlySpan<byte> at, string name) => Encoding.ASCII.GetString(at[..4]) == name;
}
