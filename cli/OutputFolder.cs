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
    private const string Ps4Folder = "PS4";
    /// <summary>What the library puts before the paths of files for the PS4.</summary>
    private const string Ps4Paths = @"ps4\";
    private const string Tomes = @"vis\";

    private readonly string _folder;
    private readonly string _waiting;
    private readonly string _progress;
    private readonly string _archive;
    /// <summary>The name the archive for the PS4 waits by.</summary>
    private readonly string _ps4Archive;
    private readonly string _ps4Place;
    private readonly bool _ps4;
    private readonly FileStream _notes;
    private readonly Ba2Writer _packed;
    /// <summary>The loose files left waiting that are not of this run.</summary>
    private readonly ConcurrentDictionary<string, bool> _left;
    /// <summary>The archive of an earlier run.</summary>
    private readonly Ba2? _old;
    private readonly Ba2? _oldPs4;
    private readonly Dictionary<string, (Ba2 Archive, Ba2.Entry File)> _oldFiles;
    private int _written;
    private Exception? _failure;

    /// <param name="fresh">Whether to read nothing of what is waiting.</param>
    /// <param name="ps4">Whether there is to be an archive for the PS4 too.</param>
    public OutputFolder(string folder, ModKey patch, bool fresh, bool ps4 = false)
    {
        _folder = folder;
        _waiting = Path.Combine(folder, Waiting, patch.FileName);
        _progress = Path.Combine(_waiting, "progress");
        _archive = ArchiveOf(patch);
        _ps4 = ps4;
        _ps4Archive = $"{_archive}.ps4";
        _ps4Place = Path.Combine(folder, Ps4ArchiveOf(patch));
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
        _oldPs4 = ps4 && File.Exists(_ps4Place) ? new Ba2(_ps4Place) : null;
        _oldFiles = FilesOf(_old).Select(f => KeyValuePair.Create(f.File.Path, f))
            .Concat(FilesOf(_oldPs4).Where(f => !IsTome(f.File.Path)).Select(f => KeyValuePair.Create(Ps4Paths + f.File.Path, f)))
            .ToDictionary(StringComparer.OrdinalIgnoreCase);
        _packed = new Ba2Writer(Staged, Index);
    }

    /// <summary>What <see cref="Note"/> took in runs that did not end.</summary>
    public byte[] Notes { get; }

    /// <summary>Whether another run can go on from this one.</summary>
    public bool HasProgress => _notes is { CanRead: true, Length: > 0 };

    /// <summary>Hears of each file of the build once it is there, one that is kept too. From many threads.</summary>
    public Action<string>? Done { get; init; }

    /// <summary>The first exception a write ended in.</summary>
    public Exception? Failure => _failure;

    /// <summary>Combined meshes of the archive that the one for the PS4 lacks, once staged.</summary>
    public int LackingPs4 { get; private set; }

    /// <summary>Whether an archive for the PS4 was removed that no longer fits.</summary>
    public bool RemovedPs4 { get; private set; }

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
            return _packed.ReadLeft(file) ?? (_oldFiles.TryGetValue(file, out var old) ? old.Archive.Read(old.File, whole: true) : null);
        }
        var path = Path.Combine(_left.ContainsKey(file) ? _waiting : _folder, file);
        return File.Exists(path) ? Lent.File(path) : null;
    }

    public void Fail(Exception e) => Interlocked.CompareExchange(ref _failure, e, null);

    /// <summary>Makes what is waiting ready for <see cref="Place"/>, and throws when that could not replace a file. Of files left waiting
    /// only those of <paramref name="kept"/> stay.</summary>
    public void Stage(IReadOnlyCollection<string> kept)
    {
        _written = _packed.Count;
        var packed = kept.Count(_packed.Keep);
        if (_written + packed > 0)
        {
            var pc = _packed.Save(ToWrite(_archive), FilesOf(_old), f => IsPs4(f) ? null : f);
            if (_ps4)
            {
                var old = FilesOf(_oldPs4).Where(f => !IsTome(f.File.Path)).Concat(FilesOf(_old).Where(f => IsTome(f.File.Path)));
                var ps4 = _packed.Save(ToWrite(_ps4Archive), old, f => IsPs4(f) ? f[Ps4Paths.Length..] : IsTome(f) ? f : null);
                LackingPs4 = pc.Except(ps4, StringComparer.OrdinalIgnoreCase).Count();
            }
        }
        _packed.Dispose();
        // Windows replaces no open file
        _old?.Dispose();
        _oldPs4?.Dispose();
        foreach (var file in _left.Keys.Except(kept, StringComparer.OrdinalIgnoreCase))
        {
            File.Delete(Path.Combine(_waiting, file));
        }
        foreach (var file in Directory.EnumerateFiles(_waiting).Select(f => PlaceOf(Path.GetFileName(f))).Where(Path.Exists))
        {
            Replacing(file, () => File.Open(file, FileMode.Open, FileAccess.Read, FileShare.None).Dispose());
        }
    }

    /// <summary>Puts the files in place, <paramref name="last"/> after all others, and returns how many this run wrote, those in the
    /// archive included. What an earlier run left in place stays unless it was written again.</summary>
    public int Place(string last)
    {
        var files = Directory.EnumerateFiles(_waiting).Select(f => Path.GetFileName(f)).OrderBy(f => f == last).ToList();
        foreach (var file in files)
        {
            var to = PlaceOf(file);
            Directory.CreateDirectory(Path.GetDirectoryName(to)!);
            Replacing(to, () => File.Move(Path.Combine(_waiting, file), to, overwrite: true));
        }
        if (!_ps4 && _written > 0 && File.Exists(_ps4Place))
        {
            Replacing(_ps4Place, () => File.Delete(_ps4Place));
            RemovedPs4 = true;
        }
        // only now: until all are in place another run may have to go on from this one
        _notes.Dispose();
        Directory.Delete(_progress, recursive: true);
        return _written + files.Count(f => f != _archive && f != _ps4Archive && !_left.ContainsKey(f));
    }

    private string PlaceOf(string file) => file == _ps4Archive ? _ps4Place : Path.Combine(_folder, file);

    private static IEnumerable<(Ba2 Archive, Ba2.Entry File)> FilesOf(Ba2? archive) => archive?.Files.Select(f => (archive, f)) ?? [];

    private static void Replacing(string file, Action act)
    {
        try
        {
            act();
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            throw new PvbException($"{file} cannot be replaced; close what has it open, such as the game or a mod tool ({e.Message})", e);
        }
    }

    public void Dispose()
    {
        _packed.Dispose();
        _notes.Dispose();
        _old?.Dispose();
        _oldPs4?.Dispose();
    }

    /// <summary>Whether a file goes in the archive: the game looks for those in no folder beside the plugin.</summary>
    private static bool IsPacked(string file) => file.Contains('\\');

    /// <summary>Whether a file is for the PS4 alone.</summary>
    public static bool IsPs4(string file) => file.StartsWith(Ps4Paths, StringComparison.OrdinalIgnoreCase);

    private static bool IsTome(string file) => file.StartsWith(Tomes, StringComparison.OrdinalIgnoreCase);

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
        foreach (var file in new[] { patch.FileName.String, StateOf(patch), $"{patch.Name}.cdx", $"{patch.Name} - Geometry.csg", ArchiveOf(patch), Ps4ArchiveOf(patch) }.Where(f => File.Exists(Path.Combine(folder, f))))
        {
            File.Delete(Path.Combine(folder, file));
        }
    }

    /// <summary>What the library knows an earlier run by.</summary>
    public static string StateOf(ModKey patch) => $"{patch.FileName}.tomes";

    public static string ArchiveOf(ModKey patch) => $"{patch.Name} - Main.ba2";

    /// <summary>Replaces the archive on a PS4.</summary>
    public static string Ps4ArchiveOf(ModKey patch) => Path.Combine(Ps4Folder, ArchiveOf(patch));
}
