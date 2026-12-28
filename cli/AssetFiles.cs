// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using Mutagen.Bethesda.Plugins;

namespace Pvb;

/// <summary>The files of a data folder as the game resolves them: a loose file over any archive, a later archive over an
/// earlier one. Archives are every <c>Fallout4 - *.ba2</c> by name but <c>Nvflex</c>, which the game's default settings do
/// not list, then <c>- Main.ba2</c> and <c>- Textures.ba2</c> of each plugin in load order. Paths are told apart without case
/// on any system. Loose files of a patch that is being built again are not read: its geometry and index, and the meshes
/// and tomes of the cells it has records of. Safe to read from many threads.</summary>
public sealed class AssetFiles : IDisposable
{
    private readonly Dictionary<string, string> _loose = new(StringComparer.OrdinalIgnoreCase);
    private readonly Dictionary<string, string> _loosePrevis = new(StringComparer.OrdinalIgnoreCase);
    private readonly Dictionary<string, (Ba2 Archive, Ba2.Entry Entry)> _packed = new(StringComparer.OrdinalIgnoreCase);
    private readonly List<Ba2> _archives = [];
    private Exception? _failure;

    /// <param name="over">A folder whose files win over those of the data folder.</param>
    public AssetFiles(string dataDir, IEnumerable<ModKey> loadOrder, Installed patches, string? over = null)
    {
        var own = patches.Plugins.SelectMany(p => new[] { $"{p.Name} - Geometry.csg", $"{p.Name}.cdx" }).ToHashSet(StringComparer.OrdinalIgnoreCase);
        var meshes = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (var cell in patches.Cells)
        {
            // as the library names what it writes
            var folder = cell.ModKey.FileName.String.Equals("Fallout4.esm", StringComparison.OrdinalIgnoreCase) ? "" : $"{cell.ModKey.FileName}\\";
            meshes.Add($"meshes\\precombined\\{folder}{cell.ID:x8}");
            own.Add($"vis\\{cell.ModKey.FileName}\\{cell.ID:x8}.uvd");
        }
        foreach (var (folder, file) in new[] { dataDir, over }.OfType<string>().SelectMany(d => Directory.EnumerateFiles(d, "*", SearchOption.AllDirectories).Select(f => (d, f))))
        {
            var path = Path.GetRelativePath(folder, file).Replace('/', '\\');
            if (path.StartsWith("meshes\\precombined\\", StringComparison.OrdinalIgnoreCase) || path.StartsWith("vis\\", StringComparison.OrdinalIgnoreCase))
            {
                _loosePrevis[path] = Path.GetRelativePath(folder, file);
            }
            var stem = path.IndexOf('_', path.LastIndexOf('\\') + 1);
            if (!own.Contains(path) && !(stem > 0 && meshes.Contains(path[..stem])))
            {
                _loose[path] = file;
            }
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

    public bool Has(string path) => _loose.ContainsKey(path) || _packed.ContainsKey(path);

    /// <summary>The path of a loose combined mesh or tome as the data folder spells it, those that are not read included, or null.</summary>
    public string? LoosePrevis(string path) => _loosePrevis.GetValueOrDefault(path);

    /// <summary>The file at a data-relative path, or null when there is none.</summary>
    public Lent? Read(string path)
    {
        path = path.Replace('/', '\\');
        return _loose.TryGetValue(path, out var file) ? Lent.File(file)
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
