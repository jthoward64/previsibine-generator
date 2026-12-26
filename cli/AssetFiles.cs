// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using Mutagen.Bethesda.Plugins;

namespace Pvb;

/// <summary>The files of a data folder as the game resolves them: a loose file over any archive, a later archive over an
/// earlier one. Archives are every <c>Fallout4 - *.ba2</c> by name but <c>Nvflex</c>, which the game's default settings do
/// not list, then <c>- Main.ba2</c> and <c>- Textures.ba2</c> of each plugin in load order. Paths are told apart without case
/// on any system. Safe to read from many threads.</summary>
public sealed class AssetFiles : IDisposable
{
    private readonly Dictionary<string, string> _loose = new(StringComparer.OrdinalIgnoreCase);
    private readonly Dictionary<string, (Ba2 Archive, Ba2.Entry Entry)> _packed = new(StringComparer.OrdinalIgnoreCase);
    private readonly List<Ba2> _archives = [];
    private Exception? _failure;

    public AssetFiles(string dataDir, IEnumerable<ModKey> loadOrder)
    {
        foreach (var file in Directory.EnumerateFiles(dataDir, "*", SearchOption.AllDirectories))
        {
            _loose[Path.GetRelativePath(dataDir, file).Replace('/', '\\')] = file;
        }
        Archives = ArchivesOf(loadOrder);
        foreach (var path in Archives)
        {
            var archive = new Ba2(path);
            _archives.Add(archive);
            foreach (var entry in archive.Files)
            {
                _packed[entry.Path.Replace('/', '\\')] = (archive, entry);
            }
        }
    }

    /// <summary>The archives read, the last over those before it.</summary>
    public IReadOnlyList<string> Archives { get; }

    /// <summary>The first exception a read ended in.</summary>
    public Exception? Failure => _failure;

    /// <summary>The file at a data-relative path, or null when there is none.</summary>
    public byte[]? Read(string path)
    {
        path = path.Replace('/', '\\');
        return _loose.TryGetValue(path, out var file) ? File.ReadAllBytes(file)
            : _packed.TryGetValue(path, out var packed) ? packed.Archive.Read(packed.Entry)
            : null;
    }

    public void Dispose() => _archives.ForEach(a => a.Dispose());

    public void Fail(Exception e) => Interlocked.CompareExchange(ref _failure, e, null);

    private List<string> ArchivesOf(IEnumerable<ModKey> loadOrder)
    {
        const string Base = "Fallout4";
        var found = _loose.Where(f => !f.Key.Contains('\\') && f.Key.EndsWith(".ba2", StringComparison.OrdinalIgnoreCase)).ToList();
        var archives = found.Where(f => f.Key.StartsWith($"{Base} - ", StringComparison.OrdinalIgnoreCase) && !f.Key.Equals($"{Base} - Nvflex.ba2", StringComparison.OrdinalIgnoreCase))
            .OrderBy(f => f.Key, StringComparer.OrdinalIgnoreCase).Select(f => f.Value).ToList();
        foreach (var plugin in loadOrder.Where(p => !p.Name.Equals(Base, StringComparison.OrdinalIgnoreCase)))
        {
            foreach (var kind in new[] { "Main", "Textures" })
            {
                if (_loose.TryGetValue($"{plugin.Name} - {kind}.ba2", out var archive))
                {
                    archives.Add(archive);
                }
            }
        }
        return archives;
    }
}
