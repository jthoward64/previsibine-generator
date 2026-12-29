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

/// <summary>What a workbench can scrap: references whose base a COBJ creates, inside the primitives linked to the bench, or
/// within <c>fItemPlacementRadius:Workshop</c> of a bench with none.</summary>
public sealed class Workshops
{
    private const float Radius = 5000f;
    private const int InitiallyDisabled = 0x800;

    private readonly World _world;
    private readonly HashSet<FormKey> _made = [];
    private readonly ConcurrentDictionary<FormKey, bool> _benchBases = [];
    private readonly FormKey? _workshop;
    private readonly FormKey? _primitive;

    public Workshops(World world)
    {
        _world = world;
        foreach (var recipe in world.Winners.All<IConstructibleObjectGetter>())
        {
            if (recipe.IsDeleted || recipe.CreatedObject is not { IsNull: false } made)
            {
                continue;
            }
            _made.Add(made.FormKey);
            if (world.Winners.TryResolve<IFormListGetter>(made.FormKey, out var list))
            {
                _made.UnionWith(list.Items.Select(i => i.FormKey));
            }
        }
        _workshop = DefaultKeyword("Workshop");
        _primitive = DefaultKeyword("WorkshopLinkedPrimitiveKeyword");
    }

    /// <summary>The benches in cells given in load order.</summary>
    public Benches Among(IReadOnlyList<ICellGetter> cells)
    {
        IEnumerable<IPlacedObjectGetter> Placed(ICellGetter cell) => CellReader.Placed(cell).OfType<IPlacedObjectGetter>();
        var keys = Each.Of(cells, c => Placed(c).Where(IsPart).Select(r => r.FormKey).ToList()).SelectMany(k => k).ToHashSet();
        return Among(Each.Of(cells, c => Placed(c).Where(r => keys.Contains(r.FormKey)).ToList()).SelectMany(r => r));
    }

    /// <summary>The benches among references given in load order, a later version of one over an earlier.</summary>
    public Benches Among(IEnumerable<IPlacedGetter> placed)
    {
        var last = new Dictionary<FormKey, IPlacedObjectGetter>();
        foreach (var r in placed.OfType<IPlacedObjectGetter>())
        {
            if (last.ContainsKey(r.FormKey) || IsPart(r))
            {
                last[r.FormKey] = r;
            }
        }
        var areas = last.Values.Where(r => r.Primitive is not null)
            .SelectMany(r => r.LinkedReferences.Where(l => l.KeywordOrReference.FormKey == _primitive).Select(l => (Bench: l.Reference.FormKey, Area: r)))
            .Distinct().ToLookup(l => l.Bench, l => l.Area);
        return new Benches(_made, last.Values.Where(IsBench).Select(b => (b.Position, areas[b.FormKey].Select(a => new Area(a)).ToList())).ToList());
    }

    private bool IsPart(IPlacedObjectGetter r) => r.Primitive is not null || IsBench(r);

    private bool IsBench(IPlacedObjectGetter r) =>
        _benchBases.GetOrAdd(r.Base.FormKey, key => _workshop is { } keyword
            && _world.Winners.TryResolve(key, r.Base.Type, out var made)
            && made is IKeywordedGetter<IKeywordGetter> { Keywords: { } keywords } && keywords.Any(k => k.FormKey == keyword));

    private FormKey? DefaultKeyword(string editorId) =>
        _world.Mods.Reverse().SelectMany(m => m.DefaultObjects).FirstOrDefault(o => editorId.Equals(o.EditorID, StringComparison.OrdinalIgnoreCase))?.Object is { IsNull: false } o ? o.FormKey : null;

    public sealed class Benches(IReadOnlySet<FormKey> made, List<(P3Float At, List<Area> Areas)> benches)
    {
        public bool CanScrap(FormKey baseKey, P3Float at)
        {
            if (!made.Contains(baseKey))
            {
                return false;
            }
            var (x, y, z) = ((double)at.X, (double)at.Y, at.Z + 3.0);
            foreach (var (bench, areas) in benches)
            {
                if (areas.Count == 0
                    ? Math.Pow(x - bench.X, 2) + Math.Pow(y - bench.Y, 2) + Math.Pow(z - bench.Z, 2) <= Radius * Radius
                    : areas.Exists(a => a.Has(x, y, z)))
                {
                    return true;
                }
            }
            return false;
        }
    }

    /// <summary>The primitive of a reference that is linked to a bench.</summary>
    public sealed class Area
    {
        private readonly bool _enabled;
        private readonly int _type;
        private readonly P3Float _at;
        private readonly P3Float _half;
        private readonly float _scale;
        // the columns of X(rx) * Y(ry) * Z(rz), whose transpose takes a point into the area's own frame
        private readonly (double X, double Y, double Z) _a, _b, _c;

        public Area(IPlacedObjectGetter area)
        {
            var (primitive, turned) = (area.Primitive!, area.Rotation);
            _enabled = (area.MajorRecordFlagsRaw & InitiallyDisabled) == 0;
            _type = (int)primitive.Type;
            _at = area.Position;
            _half = primitive.Bounds / 2;
            _scale = area.Scale ?? 1f;
            var (sx, cx) = Math.SinCos(turned.X);
            var (sy, cy) = Math.SinCos(turned.Y);
            var (sz, cz) = Math.SinCos(turned.Z);
            _a = (cy * cz, sx * sy * cz - cx * sz, cx * sy * cz + sx * sz);
            _b = (cy * sz, sx * sy * sz + cx * cz, cx * sy * sz - sx * cz);
            _c = (-sy, sx * cy, cx * cy);
        }

        public bool Has(double x, double y, double z)
        {
            if (!_enabled)
            {
                return false;
            }
            var (dx, dy, dz) = (x - _at.X, y - _at.Y, z - _at.Z);
            double Along((double X, double Y, double Z) axis) => (axis.X * dx + axis.Y * dy + axis.Z * dz) / _scale;
            var (a, b, c) = (Along(_a), Along(_b), Along(_c));
            return _type switch
            {
                1 => Math.Abs(a) <= _half.X && Math.Abs(b) <= _half.Y && Math.Abs(c) <= _half.Z,
                2 or 5 => a * a + b * b + c * c < _half.X * _half.X,
                3 => Math.Abs(a) <= _half.X && Math.Abs(b) <= 1 && Math.Abs(c) <= _half.Z,
                _ => false,
            };
        }
    }
}
