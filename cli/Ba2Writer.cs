// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Buffers;
using System.Collections.Concurrent;
using System.IO.Compression;
using System.Text;
using Microsoft.Win32.SafeHandles;

namespace Pvb;

/// <summary>A general (GNRL) BA2 archive being made. Its files are packed one after another to a file of its own, as the index,
/// which comes first in an archive, needs their number, and where each is to another, so that a writer can go on from one that did not
/// end. Safe to write to and read from many threads.</summary>
public sealed class Ba2Writer : IDisposable
{
    private const int HeaderSize = 24;
    private const int RecordSize = 36;

    private readonly SafeFileHandle _staged;
    private readonly FileStream _index;
    private readonly ConcurrentDictionary<string, Ba2.Entry> _files = new(StringComparer.OrdinalIgnoreCase);
    private readonly Dictionary<string, Ba2.Entry> _left = new(StringComparer.OrdinalIgnoreCase);
    private long _end;

    public Ba2Writer(string staged, string index)
    {
        // each begins a line, so one that is cut off spoils no other
        foreach (var line in File.Exists(index) ? File.ReadLines(index) : [])
        {
            if (line.Split(' ', 4) is [var at, var packed, var size, var path] && long.TryParse(at, out var offset) && uint.TryParse(packed, out var stored) && uint.TryParse(size, out var whole))
            {
                _left[path] = new Ba2.Entry(path, [], [new Ba2.Chunk(offset, stored, whole)]);
            }
        }
        _staged = File.OpenHandle(staged, FileMode.OpenOrCreate, FileAccess.ReadWrite);
        _end = RandomAccess.GetLength(_staged);
        _index = new FileStream(index, FileMode.Append, FileAccess.Write);
    }

    public int Count => _files.Count;

    public void Write(string path, ReadOnlySpan<byte> bytes)
    {
        using var packed = new MemoryStream(bytes.Length / 2);
        using (var deflate = new ZLibStream(packed, CompressionLevel.Optimal, leaveOpen: true))
        {
            deflate.Write(bytes);
        }
        var smaller = packed.Length < bytes.Length;
        var stored = smaller ? packed.GetBuffer().AsSpan(0, (int)packed.Length) : bytes;
        var at = Interlocked.Add(ref _end, stored.Length) - stored.Length;
        RandomAccess.Write(_staged, stored, at);
        var chunk = new Ba2.Chunk(at, smaller ? (uint)stored.Length : 0, (uint)bytes.Length);
        lock (_index)
        {
            _index.Write(Encoding.UTF8.GetBytes($"\n{chunk.Offset} {chunk.Packed} {chunk.Size} {path}"));
            _index.Flush();
        }
        _files[path] = new Ba2.Entry(path, [], [chunk]);
    }

    /// <summary>A file of the writer this one goes on from, or null. It may be damaged.</summary>
    public Lent? ReadLeft(string path) => _left.TryGetValue(path, out var file) ? Ba2.Read(_staged, file, whole: true) : null;

    /// <summary>Has a file of the writer this one goes on from in the archive too, if there was one.</summary>
    public bool Keep(string path) => _left.TryGetValue(path, out var file) && _files.TryAdd(path, file);

    /// <summary>A file written before.</summary>
    public Lent Read(string path) => _files.TryGetValue(path, out var file) ? Ba2.Read(_staged, file) : throw new FileNotFoundException($"{path} was not written");

    /// <summary>Makes the archive at <paramref name="path"/>, with the files of <paramref name="old"/> that were not written again.
    /// Files are in the order of their paths, which <paramref name="named"/> gives for those of this writer, null for one that is not to
    /// be in it. Returns the paths.</summary>
    public IReadOnlyCollection<string> Save(string path, IEnumerable<(Ba2 Archive, Ba2.Entry File)> old, Func<string, string?> named)
    {
        var files = new SortedDictionary<string, (SafeFileHandle From, Ba2.Entry File)>(StringComparer.OrdinalIgnoreCase);
        foreach (var (archive, file) in old)
        {
            files[file.Path] = (archive.Handle, file);
        }
        foreach (var file in _files.Values)
        {
            if (named(file.Path) is { } name)
            {
                files[name] = (_staged, file with { Path = name });
            }
        }
        using var to = new BinaryWriter(new FileStream(path, FileMode.Create, FileAccess.Write, FileShare.None, 1 << 20));
        var data = HeaderSize + (long)RecordSize * files.Count;
        to.Write("BTDX"u8);
        // the only version every release of the game reads
        to.Write(1u);
        to.Write("GNRL"u8);
        to.Write((uint)files.Count);
        to.Write(data + files.Values.Sum(f => Stored(f.File.Chunks[0])));
        var at = data;
        foreach (var (_, file) in files.Values)
        {
            var chunk = file.Chunks[0];
            var name = file.Path.ToLowerInvariant();
            var folder = name.LastIndexOf('\\');
            var dot = name.LastIndexOf('.');
            var extension = new byte[4];
            Encoding.UTF8.GetBytes(name[(dot + 1)..]).AsSpan().CopyTo(extension);
            to.Write(Crc(name[(folder + 1)..dot]));
            to.Write(extension);
            to.Write(Crc(name[..folder]));
            // one chunk, whose header is 16 bytes
            to.Write((byte)0);
            to.Write((byte)1);
            to.Write((ushort)16);
            to.Write(at);
            to.Write(chunk.Packed);
            to.Write(chunk.Size);
            to.Write(0xBAADF00D);
            at += Stored(chunk);
        }
        foreach (var (from, file) in files.Values)
        {
            var size = checked((int)Stored(file.Chunks[0]));
            var bytes = ArrayPool<byte>.Shared.Rent(size);
            Lent.ReadExactly(from, bytes.AsSpan(0, size), file.Chunks[0].Offset);
            to.Write(bytes, 0, size);
            ArrayPool<byte>.Shared.Return(bytes);
        }
        foreach (var name in files.Values.Select(f => Encoding.UTF8.GetBytes(f.File.Path)))
        {
            to.Write((ushort)name.Length);
            to.Write(name);
        }
        return files.Keys;
    }

    public void Dispose()
    {
        _staged.Dispose();
        _index.Dispose();
    }

    private static long Stored(Ba2.Chunk chunk) => chunk.Packed == 0 ? chunk.Size : chunk.Packed;

    /// <summary>Reflected CRC-32 with no initial or final inversion.</summary>
    private static uint Crc(string text)
    {
        var crc = 0u;
        foreach (var b in Encoding.UTF8.GetBytes(text))
        {
            crc ^= b;
            for (var i = 0; i < 8; i++)
            {
                crc = (crc & 1) != 0 ? crc >> 1 ^ 0xEDB88320 : crc >> 1;
            }
        }
        return crc;
    }
}
