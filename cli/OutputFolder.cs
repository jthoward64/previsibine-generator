// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Collections.Concurrent;
using Mutagen.Bethesda.Plugins;

namespace Pvb;

/// <summary>The folder a run writes to, for one patch: meshes and tomes in its archive, other files loose. They wait in a folder within
/// it until all are there, as a part of them does not fit the plugin that is there. What a run that did not end left waiting is read as
/// an earlier run's. Safe to write to and read from many threads.</summary>
public sealed class OutputFolder : IDisposable
{
    private const string Waiting = ".pvb-unfinished";

    private readonly string _folder;
    private readonly string _waiting;
    private readonly string _progress;
    private readonly string _archive;
    private readonly FileStream _notes;
    private readonly Ba2Writer _packed;
    /// <summary>The loose files left waiting that are not of this run.</summary>
    private readonly ConcurrentDictionary<string, bool> _left;
    /// <summary>The archive of an earlier run.</summary>
    private readonly Ba2? _old;
    private readonly Dictionary<string, Ba2.Entry> _oldFiles;
    private Exception? _failure;

    /// <param name="fresh">Whether to read nothing of what is waiting.</param>
    public OutputFolder(string folder, ModKey patch, bool fresh)
    {
        _folder = folder;
        _waiting = Path.Combine(folder, Waiting, patch.FileName);
        _progress = Path.Combine(_waiting, "progress");
        _archive = ArchiveOf(patch);
        Directory.CreateDirectory(_progress);
        // first, as no other run can then open it
        _notes = new FileStream(Path.Combine(_progress, "notes"), FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None);
        if (fresh || _notes.Length == 0)
        {
            _notes.SetLength(0);
            foreach (var file in Directory.EnumerateFiles(_waiting).Append(Staged).Append(Index))
            {
                File.Delete(file);
            }
        }
        Notes = new byte[_notes.Length];
        _notes.ReadExactly(Notes);
        _left = new(Directory.EnumerateFiles(_waiting).Select(f => KeyValuePair.Create(Path.GetFileName(f), true)), StringComparer.OrdinalIgnoreCase);
        var archive = Path.Combine(folder, _archive);
        _old = File.Exists(archive) ? new Ba2(archive) : null;
        _oldFiles = (_old?.Files ?? []).ToDictionary(f => f.Path, StringComparer.OrdinalIgnoreCase);
        _packed = new Ba2Writer(Staged, Index);
    }

    /// <summary>What <see cref="Note"/> took in runs that did not end.</summary>
    public byte[] Notes { get; }

    /// <summary>Whether another run can go on from this one.</summary>
    public bool HasProgress => _notes is { CanRead: true, Length: > 0 };

    /// <summary>The first exception a write ended in.</summary>
    public Exception? Failure => _failure;

    private string Staged => Path.Combine(_progress, "packed");

    private string Index => Path.Combine(_progress, "index");

    public void Write(string file, ReadOnlySpan<byte> bytes)
    {
        if (IsPacked(file))
        {
            _packed.Write(file, bytes);
            return;
        }
        using var to = File.Create(ToWrite(file));
        to.Write(bytes);
    }

    /// <summary>Where a loose file is to be written.</summary>
    public string ToWrite(string file)
    {
        _left.TryRemove(file, out _);
        return Path.Combine(_waiting, file);
    }

    /// <summary>Keeps what the library says of its progress, for a run that goes on from this one. Not from two threads at once.</summary>
    public void Note(ReadOnlySpan<byte> bytes)
    {
        _notes.Write(bytes);
        _notes.Flush();
    }

    /// <summary>A file written before.</summary>
    public Lent Read(string file) => IsPacked(file) ? _packed.Read(file) : Lent.File(Path.Combine(_waiting, file));

    /// <summary>A file an earlier run left, or null when there is none.</summary>
    public Lent? ReadOld(string file)
    {
        if (IsPacked(file))
        {
            return _packed.ReadLeft(file) ?? (_oldFiles.TryGetValue(file, out var entry) ? _old!.Read(entry, whole: true) : null);
        }
        var path = Path.Combine(_left.ContainsKey(file) ? _waiting : _folder, file);
        return File.Exists(path) ? Lent.File(path) : null;
    }

    public void Fail(Exception e) => Interlocked.CompareExchange(ref _failure, e, null);

    /// <summary>Puts the files in place, <paramref name="last"/> after all others, and returns how many this run wrote, those in the
    /// archive included. Of files left waiting only those of <paramref name="kept"/> are among them. What an earlier run left in
    /// place stays unless it was written again.</summary>
    public int Finish(string last, IReadOnlyCollection<string> kept)
    {
        var written = _packed.Count;
        var packed = kept.Count(_packed.Keep);
        if (written + packed > 0)
        {
            _packed.Save(Path.Combine(_waiting, _archive), _old);
        }
        _packed.Dispose();
        _notes.Dispose();
        // Windows replaces no open file
        _old?.Dispose();
        Directory.Delete(_progress, recursive: true);
        foreach (var file in _left.Keys.Except(kept, StringComparer.OrdinalIgnoreCase))
        {
            File.Delete(Path.Combine(_waiting, file));
        }
        var files = Directory.EnumerateFiles(_waiting).Select(f => Path.GetFileName(f)).OrderBy(f => f == last).ToList();
        foreach (var file in files)
        {
            File.Move(Path.Combine(_waiting, file), Path.Combine(_folder, file), overwrite: true);
        }
        return written + files.Count(f => f != _archive && !_left.ContainsKey(f));
    }

    public void Dispose()
    {
        _packed.Dispose();
        _notes.Dispose();
        _old?.Dispose();
    }

    /// <summary>Whether a file goes in the archive: the game looks for those in no folder beside the plugin.</summary>
    private static bool IsPacked(string file) => file.Contains('\\');

    /// <summary>Removes what is waiting in a folder for a patch and its parts.</summary>
    public static void Clear(string folder, ModKey patch)
    {
        var waiting = Path.Combine(folder, Waiting);
        if (!Directory.Exists(waiting))
        {
            return;
        }
        foreach (var part in Directory.EnumerateDirectories(waiting).Where(d => ModKey.TryFromFileName(Path.GetFileName(d), out var key) && Parts.NumberOf(key, patch) is not null))
        {
            Directory.Delete(part, recursive: true);
        }
        if (!Directory.EnumerateFileSystemEntries(waiting).Any())
        {
            Directory.Delete(waiting);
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
