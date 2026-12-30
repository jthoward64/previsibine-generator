// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Collections.Concurrent;
using Mutagen.Bethesda;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Mutagen.Bethesda.Plugins.Aspects;
using Mutagen.Bethesda.Plugins.Records;
using Noggog;

namespace Pvb;

/// <summary>A <see cref="PvbCell"/> by form keys.</summary>
public sealed record CellData(CellVersions Cell, IReadOnlyList<RefData> Refs, IReadOnlyList<MarkerData> Markers, LandData? Land, float DefaultLand, IReadOnlyList<FormKey> Physics, IReadOnlyList<uint> Combined)
{
    /// <summary>The forms that what is built can name: of its references those listed in XPRI, and with <paramref name="combined"/> those
    /// that can go in a combined mesh.</summary>
    public IEnumerable<FormKey> Named(bool combined) =>
        (combined ? Refs.Where(r => r.IsCombinable).Select(r => r.Key) : [])
            .Concat(Markers.Select(m => m.Key))
            .Concat(Physics)
            .Append(Cell.Key)
            .Concat(Cell.Worldspace is { } w ? [w.Key] : [])
            .Concat(Land is { } l ? [l.Key] : [])
            .Where(k => !k.IsNull);
}

/// <summary>A <see cref="PvbRef"/>. A linked reference without a keyword is a null key, and left out when it leads to no more than scenery.</summary>
public sealed record RefData(FormKey Key, BaseData Base, IReadOnlyList<(string From, string To, float? Remap)> Swap,
    P3Float Position, P3Float Rotation, float Scale, uint RefFlags, PvbFacts Facts, IReadOnlyList<FormKey> Linked, FormKey Room, byte? AlphaCutoff)
{
    public bool IsCombinable { get; } = Native.IsCombinable(Base.Kind, RefFlags, Base.Flags, Facts, Linked.Count == 0 ? [] : Linked.Select(Forms.OfGame.Id).ToArray());
}

/// <summary>What a <see cref="PvbRef"/> has of its base, one for all references of it.</summary>
/// <param name="Swap">For references without one of their own.</param>
public sealed record BaseData(IFormLinkGetter Link, string? EditorId, PvbKind Kind, string Model, IReadOnlyList<(string From, string To, float? Remap)> Swap, float? Remap, (float Amplitude, float Frequency)? Leaf,
    IObjectBoundsGetter? Bounds, uint Flags, IReadOnlyList<PartData> Parts);

/// <summary>A <see cref="PvbPart"/>.</summary>
public sealed record PartData(string Model, IReadOnlyList<(string From, string To, float? Remap)> Swap, float? Remap, IReadOnlyList<(P3Float Position, P3Float Rotation, float Scale)> Placements);

public sealed record MarkerData(FormKey Key, bool Portal, bool Master, P3Float Position, P3Float Rotation, float Scale, P3Float HalfExtents, IReadOnlyList<FormKey> Linked);

public sealed record LandData(FormKey Key, float Offset, sbyte[] Deltas);

/// <summary>Reads cells as the load order has them.</summary>
public sealed class CellReader
{
    public const float CellSize = 4096f;

    private readonly World _world;
    private readonly Workshops _workshops;
    private readonly Dictionary<FormKey, FormKey> _movedTo = [];
    private readonly ConcurrentDictionary<FormKey, Lazy<WorldspaceData>> _worldspaces = [];
    // far fewer than references
    private readonly ConcurrentDictionary<(FormKey Key, Type Type), Lazy<BaseData?>> _bases = [];
    private readonly ConcurrentDictionary<FormKey, Lazy<IReadOnlyList<(string From, string To, float? Remap)>>> _swaps = [];

    public CellReader(World world)
    {
        _world = world;
        world.Winners.Read(typeof(IPlaceableObjectGetter), typeof(INpcGetter), typeof(IHazardGetter), typeof(IProjectileGetter), typeof(IStaticGetter), typeof(IStaticTargetGetter), typeof(IMaterialSwapGetter));
        _workshops = new Workshops(world);
        // the last override of a reference says which cell it is in
        var overrides = Each.Of(world.Mods.Where(m => m.ModHeader.MasterReferences.Count > 0), mod =>
        {
            var cells = mod.Cells.SelectMany(b => b.SubBlocks).SelectMany(s => s.Cells)
                .Concat(mod.Worldspaces.SelectMany(w => w.SubCells.SelectMany(b => b.Items).SelectMany(s => s.Items).Concat(w.TopCell is { } top ? [top] : [])));
            return cells.SelectMany(c => Placed(c).Select(p => p.FormKey).Where(k => k.ModKey != mod.ModKey).Select(k => (Placed: k, Cell: c.FormKey))).ToList();
        });
        foreach (var (placed, cell) in overrides.SelectMany(o => o))
        {
            _movedTo[placed] = cell;
        }
    }

    /// <summary>The last version of a reference and the cell it is in, or null. The cell of one that its worldspace holds is
    /// <see cref="IWorldspaceGetter.TopCell"/>.</summary>
    public static (IPlacedGetter Placed, ICellGetter Cell, WorldspaceVersions? Worldspace)? Find(World world, FormKey key)
    {
        foreach (var mod in world.Mods.Reverse().Where(m => m.ModKey == key.ModKey || m.ModHeader.MasterReferences.Any(r => r.Master == key.ModKey)))
        {
            var cells = mod.Cells.SelectMany(b => b.SubBlocks).SelectMany(s => s.Cells).Select(c => (Cell: c, Worldspace: (WorldspaceVersions?)null))
                .Concat(mod.Worldspaces.SelectMany(w => w.SubCells.SelectMany(b => b.Items).SelectMany(s => s.Items).Concat(w.TopCell is { } top ? [top] : [])
                    .Select(c => (Cell: c, Worldspace: (WorldspaceVersions?)world.Worldspaces[w.FormKey]))));
            var found = cells.AsParallel().Select(c => (Placed: Placed(c.Cell).FirstOrDefault(p => p.FormKey == key), c.Cell, c.Worldspace)).FirstOrDefault(c => c.Placed is not null);
            if (found.Placed is not null)
            {
                return found!;
            }
        }
        return null;
    }

    /// <summary>Reads many at once, in their order.</summary>
    public List<CellData> Read(IEnumerable<CellVersions> cells)
    {
        var all = cells.ToList();
        // first, as every cell of one waits for it, and each is read on many threads
        foreach (var worldspace in all.Select(c => c.Worldspace).OfType<WorldspaceVersions>().Distinct())
        {
            WorldspaceOf(worldspace);
        }
        return Each.Of(all, Read);
    }

    private CellData Read(CellVersions cell)
    {
        var worldspace = cell.Worldspace is { } w ? WorldspaceOf(w) : null;
        // a reference stays where its first version comes, so that an override does not reorder a cell
        var order = new List<FormKey>();
        var last = new Dictionary<FormKey, IPlacedGetter>();
        var persistent = worldspace?.PersistentAt(cell.Grid) ?? [];
        foreach (var (placed, here) in cell.Versions.SelectMany(v => Placed(v.Record)).Select(p => (p, IsIn(p, cell.Key))).Concat(persistent.Select(p => (p, true))))
        {
            order.Add(placed.FormKey);
            if (here)
            {
                last[placed.FormKey] = placed;
            }
        }
        var refs = order.Distinct().Where(last.ContainsKey).Select(k => last[k]).ToList();
        var benches = worldspace?.Benches ?? _workshops.Among(refs);
        IPlacedGetter? Find(FormKey key) => last.GetValueOrDefault(key) ?? worldspace?.Persistent(key);
        return new CellData(
            cell,
            refs.Select(r => Read(r, benches, Find)).OfType<RefData>().ToList(),
            cell.Worldspace is null ? refs.Where(r => !r.IsDeleted).Select(Marker).OfType<MarkerData>().ToList() : [],
            worldspace?.LandOf(cell),
            cell.Worldspace?.Winner.LandDefaults?.DefaultLandHeight ?? 0f,
            Physics(cell.Winner, last),
            cell.Winner.CombinedMeshes?.ToList() ?? []);
    }

    /// <summary>The references of a cell its XPRI lists, by the masters of its plugin or, as <see cref="Places"/> writes them, by a
    /// load order. Of the latter only the lower three bytes are certain.</summary>
    private static List<FormKey> Physics(ICellGetter cell, Dictionary<FormKey, IPlacedGetter> here)
    {
        var listed = cell.PhysicsReferences?.Select(r => r.FormKey).Where(k => !k.IsNull).ToList() ?? [];
        if (listed.All(here.ContainsKey))
        {
            return listed;
        }
        var byId = here.Keys.ToLookup(k => k.ID);
        return listed.SelectMany(k => here.ContainsKey(k) ? [k] : byId[k.ID]).Distinct().ToList();
    }

    public static IEnumerable<IPlacedGetter> Placed(ICellGetter cell) => cell.Persistent.Concat(cell.Temporary);

    private bool IsIn(IPlacedGetter placed, FormKey cell) => !_movedTo.TryGetValue(placed.FormKey, out var at) || at == cell;

    private WorldspaceData WorldspaceOf(WorldspaceVersions world) =>
        _worldspaces.GetOrAdd(world.Key, _ => new Lazy<WorldspaceData>(() => new WorldspaceData(this, world))).Value;

    /// <summary>Null for a reference that draws nothing: its base has no model.</summary>
    private RefData? Read(IPlacedGetter placed, Workshops.Benches benches, Func<FormKey, IPlacedGetter?> find)
    {
        if (BaseOf(placed) is not { IsNull: false } link
            || _bases.GetOrAdd((link.FormKey, link.Type), _ => new(() => ReadBase(link))).Value is not { } made
            || placed is not IPositionRotationGetter at)
        {
            return null;
        }
        var facts = PvbFacts.None;
        var linked = new List<FormKey>();
        var room = FormKey.Null;
        void Fact(bool has, PvbFacts fact) => facts |= has ? fact : PvbFacts.None;
        Fact(EnableParentOf(placed) is not null, PvbFacts.EnableParent);
        Fact(benches.CanScrap(link.FormKey, at.Position), PvbFacts.Workshop);
        var swap = made.Swap;
        if (placed is IPlacedObjectGetter o)
        {
            Fact(!o.AttachRef.IsNull, PvbFacts.Attach);
            Fact(!o.Emittance.IsNull, PvbFacts.Emittance);
            Fact(o.LocationRefTypes is { Count: > 0 }, PvbFacts.LocationRefType);
            Fact(o.VirtualMachineAdapter is not null, PvbFacts.Scripted);
            Fact(made.Kind == PvbKind.Door && o.TeleportDestination is not null, PvbFacts.LoadDoor);
            linked.AddRange(o.LinkedReferences.Where(l => !l.KeywordOrReference.IsNull || !IsScenery(find(l.Reference.FormKey))).Select(l => l.KeywordOrReference.FormKey));
            swap = o.MaterialSwap.IsNull ? swap : Substitutions(o.MaterialSwap);
            room = o.MultiBoundReference.FormKey;
        }
        return new RefData(placed.FormKey, made, swap, at.Position, at.Rotation, ScaleOf(placed) ?? 1f, (uint)placed.MajorRecordFlagsRaw, facts, linked, room, (placed as IPlacedObjectGetter)?.Alpha?.Cutoff);
    }

    /// <summary>Whether it is a static that nothing switches, moves or follows links from, the distant model of a building among them: its
    /// parts link to it, some without the keyword for that. Its base is a marker (0x800000) with a distant model (0x8000).</summary>
    private bool IsScenery(IPlacedGetter? placed) =>
        placed is IPlacedObjectGetter { VirtualMachineAdapter: null, EnableParent: null, LocationRefTypes: null or { Count: 0 }, LinkedReferences.Count: 0 } o
        && !o.IsDeleted && (o.MajorRecordFlagsRaw & 0x800) == 0
        && _bases.GetOrAdd((o.Base.FormKey, o.Base.Type), _ => new(() => ReadBase(o.Base))).Value is { Kind: PvbKind.Static or PvbKind.StaticCollection } b
        && (b.Flags & 0x80_8000) != 0x80_0000;

    /// <summary>Null for one without a model.</summary>
    private BaseData? ReadBase(IFormLinkGetter link)
    {
        if (!_world.Winners.TryResolve(link.FormKey, link.Type, out var made)
            || made is not IModeledGetter { Model: { } model }
            || model.File?.GivenPath is not { Length: > 0 } path)
        {
            return null;
        }
        return new BaseData(
            link,
            made.EditorID,
            made switch
            {
                IStaticGetter => PvbKind.Static,
                IStaticCollectionGetter => PvbKind.StaticCollection,
                IFurnitureGetter => PvbKind.Furniture,
                IDoorGetter => PvbKind.Door,
                _ => PvbKind.Other,
            },
            path,
            Substitutions(model.MaterialSwap),
            model.ColorRemappingIndex,
            made switch
            {
                // a record without them reads as zeros
                IStaticGetter { LeafAmplitude: var amplitude, LeafFrequency: var frequency } when (amplitude, frequency) != (0f, 0f) => (amplitude, frequency),
                IStaticCollectionGetter => null,
                _ => (1f, 1f),
            },
            (made as IObjectBoundedGetter)?.ObjectBounds,
            (uint)made.MajorRecordFlagsRaw,
            made is IStaticCollectionGetter collection ? PartsOf(collection) : []);
    }

    /// <summary>None unless every part has a model.</summary>
    private IReadOnlyList<PartData> PartsOf(IStaticCollectionGetter collection)
    {
        var parts = new List<PartData>();
        foreach (var part in collection.Parts)
        {
            if (!_world.Winners.TryResolve(part.Static.FormKey, part.Static.Type, out var made)
                || made is not IModeledGetter { Model: { } model }
                || model.File?.GivenPath is not { Length: > 0 } path)
            {
                return [];
            }
            parts.Add(new PartData(path, Substitutions(model.MaterialSwap), model.ColorRemappingIndex, part.Placements?.Select(p => (p.Position, p.Rotation, p.Scale)).ToList() ?? []));
        }
        return parts;
    }

    private IReadOnlyList<(string From, string To, float? Remap)> Substitutions(IFormLinkGetter<IMaterialSwapGetter> swap) =>
        swap.IsNull ? [] : _swaps.GetOrAdd(swap.FormKey, k => new(() => ReadSwap(k))).Value;

    private IReadOnlyList<(string From, string To, float? Remap)> ReadSwap(FormKey swap) =>
        _world.Winners.TryResolve<IMaterialSwapGetter>(swap, out var made)
            ? made.Substitutions.Select(s => (From: s.OriginalMaterial?.GivenPath ?? "", To: s.ReplacementMaterial?.GivenPath ?? "", s.ColorRemappingIndex))
                .Where(s => s.From.Length > 0 && s.To.Length > 0).ToList()
            : [];

    private MarkerData? Marker(IPlacedGetter placed)
    {
        if (placed is not IPlacedObjectGetter { Primitive: { } primitive } o
            || !_world.Winners.TryResolve<IStaticGetter>(o.Base.FormKey, out var kind)
            || kind.EditorID is not ("RoomMarker" or "PortalMarker"))
        {
            return null;
        }
        return new MarkerData(o.FormKey, kind.EditorID == "PortalMarker", ((o.Unknown ?? 0) & 1) != 0, o.Position, o.Rotation, o.Scale ?? 1f, primitive.Bounds / 2, o.LinkedRooms.Select(l => l.FormKey).ToList());
    }

    public static IFormLinkGetter? BaseOf(IPlacedGetter placed) => placed switch
    {
        IPlacedObjectGetter o => o.Base,
        IPlacedNpcGetter n => n.Base,
        IPlacedHazardGetter h => h.Hazard,
        IPlacedArrowGetter a => a.Projectile,
        IPlacedBeamGetter b => b.Projectile,
        IPlacedFlameGetter f => f.Projectile,
        IPlacedConeGetter c => c.Projectile,
        IPlacedBarrierGetter b => b.Projectile,
        IPlacedTrapGetter t => t.Projectile,
        IPlacedMissileGetter m => m.Projectile,
        _ => null,
    };

    private static float? ScaleOf(IPlacedGetter placed) => placed switch
    {
        IPlacedObjectGetter o => o.Scale,
        IPlacedNpcGetter n => n.Scale,
        IAPlacedTrapGetter t => t.Scale,
        _ => null,
    };

    private static IEnableParentGetter? EnableParentOf(IPlacedGetter placed) => placed switch
    {
        IPlacedObjectGetter o => o.EnableParent,
        IPlacedNpcGetter n => n.EnableParent,
        IAPlacedTrapGetter t => t.EnableParent,
        _ => null,
    };

    /// <summary>What cells of a worldspace take from it, read once.</summary>
    private sealed class WorldspaceData
    {
        private readonly Dictionary<FormKey, IPlacedGetter> _last = [];
        private readonly ILookup<(int X, int Y), IPlacedGetter> _persistent;
        private readonly bool _hasLand;
        private readonly List<WorldspaceVersions> _landParents = [];

        public WorldspaceData(CellReader reader, WorldspaceVersions world)
        {
            var order = new List<FormKey>();
            foreach (var top in world.Versions.Select(v => v.Record.TopCell).OfType<ICellGetter>())
            {
                foreach (var placed in top.Persistent.Where(p => p is IPositionRotationGetter && reader.IsIn(p, top.FormKey)))
                {
                    if (!_last.ContainsKey(placed.FormKey))
                    {
                        order.Add(placed.FormKey);
                    }
                    _last[placed.FormKey] = placed;
                }
            }
            _persistent = order.Select(k => _last[k]).ToLookup(p => ((IPositionRotationGetter)p).Position is var at ? (Floor(at.X), Floor(at.Y)) : default);
            Benches = reader._workshops.Among(world.Versions.SelectMany(v => v.Record.SubCells.SelectMany(b => b.Items).SelectMany(s => s.Items).Concat(v.Record.TopCell is { } top ? [top] : [])).ToList());
            _hasLand = !world.Winner.Flags.HasFlag(Worldspace.Flag.NoLandscape);
            for (var at = world; at.Winner.Parent is { } parent && parent.Flags.HasFlag(WorldspaceParent.Flag.UseLandData)
                && reader._world.Worldspaces.TryGetValue(parent.Worldspace.FormKey, out var above) && above != world && !_landParents.Contains(above); at = above)
            {
                _landParents.Add(above);
            }
        }

        public Workshops.Benches Benches { get; }

        public IPlacedGetter? Persistent(FormKey key) => _last.GetValueOrDefault(key);

        public IEnumerable<IPlacedGetter> PersistentAt((int X, int Y) grid) => _persistent[grid];

        /// <summary>The last version of the cell's terrain, else that of the worldspace it takes its land from, which goes by
        /// the cell's own form.</summary>
        public LandData? LandOf(CellVersions cell)
        {
            if (!_hasLand)
            {
                return null;
            }
            var own = Last(cell);
            var land = own ?? _landParents.Select(w => w.Cells.TryGetValue(cell.Grid, out var above) ? Last(above) : null).FirstOrDefault(l => l is not null);
            if (land?.VertexHeightMap is not { HeightMap: var map } heights)
            {
                return null;
            }
            var deltas = new sbyte[map.Width * map.Height];
            for (var y = 0; y < map.Height; y++)
            {
                for (var x = 0; x < map.Width; x++)
                {
                    deltas[y * map.Width + x] = (sbyte)map[x, y];
                }
            }
            return new LandData(own?.FormKey ?? cell.Key, heights.Offset, deltas);
        }

        private static ILandscapeGetter? Last(CellVersions cell) => cell.Versions.Select(v => v.Record.Landscape).LastOrDefault(l => l is not null);

        private static int Floor(float v) => (int)MathF.Floor(v / CellSize);
    }
}
