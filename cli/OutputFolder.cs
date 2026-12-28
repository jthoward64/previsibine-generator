// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using Mutagen.Bethesda.Plugins;

namespace Pvb;

/// <summary>The folder a run writes to, for one patch: meshes and tomes in its archive, other files loose. They wait in a folder within
/// it until all are there, as a part of them does not fit the plugin that is there, and are removed if they never are. Safe
/// to write to and read from many threads.</summary>
public sealed class OutputFolder : IDisposable
{
    private const string Waiting = ".pvb-unfinished";

    private readonly string _folder;
    private readonly string _waiting;
    private readonly string _archive;
    private readonly string _staged;
    private readonly Ba2Writer _packed;
    /// <summary>The archive of an earlier run.</summary>
    private readonly Ba2? _old;
    private readonly Dictionary<string, Ba2.Entry> _oldFiles;
    private Exception? _failure;

    public OutputFolder(string folder, ModKey patch)
    {
        _folder = folder;
        _waiting = Path.Combine(folder, Waiting, patch.FileName);
        _archive = ArchiveOf(patch);
        _staged = Path.Combine(_waiting, "packed");
        var archive = Path.Combine(folder, _archive);
        _old = File.Exists(archive) ? new Ba2(archive) : null;
        _oldFiles = (_old?.Files ?? []).ToDictionary(f => f.Path, StringComparer.OrdinalIgnoreCase);
        Directory.CreateDirectory(_waiting);
        _packed = new Ba2Writer(_staged);
    }

    /// <summary>The first exception a write ended in.</summary>
    public Exception? Failure => _failure;

    /// <summary>Where a loose file of the folder waits.</summary>
    public string PathOf(string file) => Path.Combine(_waiting, file);

    public void Write(string file, ReadOnlySpan<byte> bytes)
    {
        if (IsPacked(file))
        {
            _packed.Write(file, bytes);
            return;
        }
        using var to = File.Create(PathOf(file));
        to.Write(bytes);
    }

    /// <summary>A file written before.</summary>
    public Lent Read(string file) => IsPacked(file) ? _packed.Read(file) : Lent.File(PathOf(file));

    /// <summary>A file an earlier run left, or null when there is none.</summary>
    public Lent? ReadOld(string file)
    {
        if (IsPacked(file))
        {
            return _oldFiles.TryGetValue(file, out var entry) ? _old!.Read(entry) : null;
        }
        var path = Path.Combine(_folder, file);
        return File.Exists(path) ? Lent.File(path) : null;
    }

    public void Fail(Exception e) => Interlocked.CompareExchange(ref _failure, e, null);

    /// <summary>Puts the files in place, <paramref name="last"/> after all others, and returns how many there were, those in the
    /// archive included. What an earlier run left stays unless it was written again.</summary>
    public int Finish(string last)
    {
        var packed = _packed.Count;
        if (packed > 0)
        {
            _packed.Save(PathOf(_archive), _old);
        }
        _packed.Dispose();
        // Windows replaces no open file
        _old?.Dispose();
        File.Delete(_staged);
        var files = Directory.EnumerateFiles(_waiting).Select(f => Path.GetFileName(f)).OrderBy(f => f == last).ToList();
        foreach (var file in files)
        {
            File.Move(PathOf(file), Path.Combine(_folder, file), overwrite: true);
        }
        return packed + files.Count(f => f != _archive);
    }

    public void Dispose()
    {
        _packed.Dispose();
        _old?.Dispose();
        Directory.Delete(_waiting, recursive: true);
    }

    /// <summary>Whether a file goes in the archive: the game looks for those in no folder beside the plugin.</summary>
    private static bool IsPacked(string file) => file.Contains('\\');

    /// <summary>Removes what runs left unfinished in a folder.</summary>
    public static void Clear(string folder)
    {
        var waiting = Path.Combine(folder, Waiting);
        if (Directory.Exists(waiting))
        {
            Directory.Delete(waiting, recursive: true);
        }
    }

    /// <summary>Removes the files of a patch that is no longer part of what is built.</summary>
    public static void Retire(string folder, ModKey patch)
    {
        // the plugin first: the game reads the rest for it alone
        foreach (var file in new[] { patch.FileName.String, StateOf(patch), $"{patch.Name}.cdx", $"{patch.Name} - Geometry.csg", ArchiveOf(patch) })
        {
            File.Delete(Path.Combine(folder, file));
        }
    }

    /// <summary>What the library knows an earlier run by.</summary>
    public static string StateOf(ModKey patch) => $"{patch.FileName}.tomes";

    private static string ArchiveOf(ModKey patch) => $"{patch.Name} - Main.ba2";
}
