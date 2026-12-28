// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Buffers;
using System.IO.Compression;
using System.Text;
using Microsoft.Win32.SafeHandles;

namespace Pvb;

/// <summary>A general (GNRL) or texture (DX10) BA2 archive, a texture read as a DDS file. Safe to read from many threads.
/// Mutagen 0.55 gives the packed files of version 8 archives as they are packed, and no textures.</summary>
public sealed class Ba2 : IDisposable
{
    private readonly SafeFileHandle _file;

    public Ba2(string path)
    {
        _file = File.OpenHandle(path);
        try
        {
            using var reader = new BinaryReader(new BufferedStream(new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read), 1 << 16), Encoding.UTF8);
            Files = ReadIndex(reader, path);
        }
        catch (EndOfStreamException)
        {
            _file.Dispose();
            throw new PvbException($"{path}: a truncated archive");
        }
        catch
        {
            _file.Dispose();
            throw;
        }
    }

    public IReadOnlyList<Entry> Files { get; }

    /// <summary>What <see cref="Files"/> are read from.</summary>
    public SafeFileHandle Handle => _file;

    public Lent Read(Entry entry, bool whole = false) => Read(_file, entry, whole);

    /// <summary>The file of <paramref name="entry"/>, whose chunks are in <paramref name="from"/>; with <paramref name="whole"/> an error where a
    /// chunk is damaged past the last byte it gives, as one that is to be copied packed must not be.</summary>
    public static Lent Read(SafeFileHandle from, Entry entry, bool whole = false) => new(checked((int)(entry.Header.Length + entry.Chunks.Sum(c => (long)c.Size))), to =>
    {
        entry.Header.CopyTo(to);
        to = to[entry.Header.Length..];
        foreach (var chunk in entry.Chunks)
        {
            var size = checked((int)chunk.Size);
            if (chunk.Packed == 0)
            {
                Lent.ReadExactly(from, to[..size], chunk.Offset);
            }
            else
            {
                var packed = ArrayPool<byte>.Shared.Rent(checked((int)chunk.Packed));
                try
                {
                    Lent.ReadExactly(from, packed.AsSpan(0, (int)chunk.Packed), chunk.Offset);
                    using var inflate = new ZLibStream(new MemoryStream(packed, 0, (int)chunk.Packed), CompressionMode.Decompress);
                    inflate.ReadExactly(to[..size]);
                    if (whole && inflate.ReadByte() != -1)
                    {
                        throw new InvalidDataException($"{entry.Path}: more in it than its size");
                    }
                }
                finally
                {
                    ArrayPool<byte>.Shared.Return(packed);
                }
            }
            to = to[size..];
        }
    });

    public void Dispose() => _file.Dispose();

    private static List<Entry> ReadIndex(BinaryReader reader, string path)
    {
        var magic = Encoding.ASCII.GetString(reader.ReadBytes(4));
        var version = reader.ReadUInt32();
        var format = Encoding.ASCII.GetString(reader.ReadBytes(4));
        var count = reader.ReadInt32();
        var names = reader.ReadInt64();
        // later versions are other games'
        if (magic != "BTDX" || version is not (1 or 7 or 8) || format is not ("GNRL" or "DX10"))
        {
            throw new PvbException($"{path}: not a Fallout 4 archive");
        }
        var records = new (byte[] Header, Chunk[] Chunks)[count];
        for (var i = 0; i < count; i++)
        {
            // hashes of the path
            reader.ReadBytes(13);
            var chunks = new Chunk[reader.ReadByte()];
            reader.ReadUInt16();
            byte[] header = [];
            if (format == "DX10")
            {
                var (height, width, mips, dxgi, cube) = (reader.ReadUInt16(), reader.ReadUInt16(), reader.ReadByte(), reader.ReadByte(), (reader.ReadUInt16() & 1) != 0);
                header = DdsHeader(width, height, mips, dxgi, cube);
            }
            for (var c = 0; c < chunks.Length; c++)
            {
                chunks[c] = new Chunk(reader.ReadInt64(), reader.ReadUInt32(), reader.ReadUInt32());
                // a texture's first and last mip, and an end mark
                reader.ReadBytes(format == "DX10" ? 8 : 4);
            }
            records[i] = (header, chunks);
        }
        reader.BaseStream.Position = names;
        return [.. records.Select(r => new Entry(Encoding.UTF8.GetString(reader.ReadBytes(reader.ReadUInt16())), r.Header, r.Chunks))];
    }

    private static byte[] DdsHeader(uint width, uint height, uint mips, uint format, bool cube)
    {
        uint[] words =
        [
            // magic, size, flags (caps, height, width, pixel format, mips), height, width, pitch, depth, mips, unused
            0x20534444, 124, 0x2_1007, height, width, 0, 0, mips, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            // pixel format: size, flags (four CC), "DX10", masks
            32, 4, 0x30315844, 0, 0, 0, 0, 0,
            // caps (texture, mips, complex), caps 2 (cube, all faces), unused
            0x40_1008, cube ? 0xFE00u : 0, 0, 0, 0,
            // format, dimension (2D), flags (cube), array size, alpha mode
            format, 3, cube ? 4u : 0, 1, 0,
        ];
        var bytes = new byte[words.Length * sizeof(uint)];
        Buffer.BlockCopy(words, 0, bytes, 0, bytes.Length);
        return bytes;
    }

    public sealed record Entry(string Path, byte[] Header, Chunk[] Chunks);

    /// <summary>Part of a file: <paramref name="Packed"/> bytes of zlib, or 0 when it is stored.</summary>
    public readonly record struct Chunk(long Offset, uint Packed, uint Size);
}
