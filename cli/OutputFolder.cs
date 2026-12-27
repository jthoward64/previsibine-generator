// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

namespace Pvb;

/// <summary>The folder a run writes to. Its files wait in a folder within it until all are there, as a part of them does not
/// fit the plugin that is there, and are removed if they never are. Safe to write to from many threads.</summary>
public sealed class OutputFolder : IDisposable
{
    private const string Waiting = ".pvb-unfinished";

    private readonly string _folder;
    private readonly string _waiting;
    private Exception? _failure;

    public OutputFolder(string folder)
    {
        _folder = folder;
        _waiting = Path.Combine(folder, Waiting);
        Dispose();
        Directory.CreateDirectory(_waiting);
    }

    /// <summary>The first exception a write ended in.</summary>
    public Exception? Failure => _failure;

    /// <summary>Where a file of the folder waits.</summary>
    public string PathOf(string file) => Path.Combine(_waiting, file.Replace('\\', Path.DirectorySeparatorChar));

    public void Write(string file, ReadOnlySpan<byte> bytes)
    {
        var path = PathOf(file);
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        using var to = File.Create(path);
        to.Write(bytes);
    }

    /// <summary>A file written before.</summary>
    public byte[] Read(string file) => File.ReadAllBytes(PathOf(file));

    public void Fail(Exception e) => Interlocked.CompareExchange(ref _failure, e, null);

    /// <summary>Puts the files in place, <paramref name="last"/> after all others, and returns how many there were.</summary>
    public int Finish(string last)
    {
        var files = Directory.EnumerateFiles(_waiting, "*", SearchOption.AllDirectories).Select(f => Path.GetRelativePath(_waiting, f)).OrderBy(f => f == last).ToList();
        foreach (var file in files)
        {
            var path = Path.Combine(_folder, file);
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            File.Move(Path.Combine(_waiting, file), path, overwrite: true);
        }
        return files.Count;
    }

    public void Dispose()
    {
        if (Directory.Exists(_waiting))
        {
            Directory.Delete(_waiting, recursive: true);
        }
    }
}
