// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using Mutagen.Bethesda;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Mutagen.Bethesda.Plugins.Aspects;
using Mutagen.Bethesda.Plugins.Cache;
using Mutagen.Bethesda.Plugins.Records;
using Noggog;

namespace Pvb;

/// <summary>What a workbench can scrap: references whose base a COBJ creates, inside the primitives linked to the bench, or
/// within <c>fItemPlacementRadius:Workshop</c> of a bench with none.</summary>
public sealed class Workshops
{
    private const float Radius = 5000f;
    private const int InitiallyDisabled = 0x800;

    private readonly ILinkCache _links;
    private readonly HashSet<FormKey> _made = [];
    private readonly Dictionary<FormKey, bool> _benchBases = [];
    private readonly FormKey? _workshop;
    private readonly FormKey? _primitive;

    public Workshops(World world)
    {
        _links = world.Links;
        foreach (var recipe in world.Links.PriorityOrder.WinningOverrides<IConstructibleObjectGetter>())
        {
            if (recipe.IsDeleted || recipe.CreatedObject is not { IsNull: false } made)
            {
                continue;
            }
            _made.Add(made.FormKey);
            if (_links.TryResolve<IFormListGetter>(made.FormKey, out var list))
            {
                _made.UnionWith(list.Items.Select(i => i.FormKey));
            }
        }
        _workshop = DefaultKeyword("Workshop");
        _primitive = DefaultKeyword("WorkshopLinkedPrimitiveKeyword");
    }

    /// <summary>The benches among references given in load order, a later version of one over an earlier.</summary>
    public Benches Among(IEnumerable<IPlacedGetter> placed)
    {
        var last = new Dictionary<FormKey, IPlacedObjectGetter>();
        foreach (var r in placed.OfType<IPlacedObjectGetter>())
        {
            if (last.ContainsKey(r.FormKey) || r.Primitive is not null || IsBench(r))
            {
                last[r.FormKey] = r;
            }
        }
        var areas = last.Values.Where(r => r.Primitive is not null)
            .SelectMany(r => r.LinkedReferences.Where(l => l.KeywordOrReference.FormKey == _primitive).Select(l => (Bench: l.Reference.FormKey, Area: r)))
            .Distinct().ToLookup(l => l.Bench, l => l.Area);
        return new Benches(_made, last.Values.Where(IsBench).Select(b => (b.Position, areas[b.FormKey].ToList())).ToList());
    }

    private bool IsBench(IPlacedObjectGetter r)
    {
        if (!_benchBases.TryGetValue(r.Base.FormKey, out var bench))
        {
            _benchBases[r.Base.FormKey] = bench = _workshop is { } keyword
                && _links.TryResolve(r.Base.FormKey, r.Base.Type, out var made)
                && made is IKeywordedGetter<IKeywordGetter> { Keywords: { } keywords } && keywords.Any(k => k.FormKey == keyword);
        }
        return bench;
    }

    private FormKey? DefaultKeyword(string editorId) =>
        _links.TryResolve<IDefaultObjectGetter>(editorId, out var made) && made.Object is { IsNull: false } o ? o.FormKey : null;

    public sealed class Benches(IReadOnlySet<FormKey> made, List<(P3Float At, List<IPlacedObjectGetter> Areas)> benches)
    {
        public bool CanScrap(FormKey baseKey, P3Float at)
        {
            if (!made.Contains(baseKey))
            {
                return false;
            }
            double[] p = [at.X, at.Y, at.Z + 3.0];
            return benches.Exists(b => b.Areas.Count == 0
                ? Math.Pow(p[0] - b.At.X, 2) + Math.Pow(p[1] - b.At.Y, 2) + Math.Pow(p[2] - b.At.Z, 2) <= Radius * Radius
                : b.Areas.Exists(a => (a.MajorRecordFlagsRaw & InitiallyDisabled) == 0 && Inside(a, p)));
        }

        private static bool Inside(IPlacedObjectGetter area, double[] p)
        {
            var (sx, cx) = Math.SinCos(area.Rotation.X);
            var (sy, cy) = Math.SinCos(area.Rotation.Y);
            var (sz, cz) = Math.SinCos(area.Rotation.Z);
            // the columns of X(rx) * Y(ry) * Z(rz), whose transpose takes a point into the area's own frame
            double[][] axes =
            [
                [cy * cz, sx * sy * cz - cx * sz, cx * sy * cz + sx * sz],
                [cy * sz, sx * sy * sz + cx * cz, cx * sy * sz - sx * cz],
                [-sy, sx * cy, cx * cy],
            ];
            double[] d = [p[0] - area.Position.X, p[1] - area.Position.Y, p[2] - area.Position.Z];
            var l = axes.Select(a => (a[0] * d[0] + a[1] * d[1] + a[2] * d[2]) / (area.Scale ?? 1f)).ToArray();
            var half = area.Primitive!.Bounds / 2;
            return (int)area.Primitive.Type switch
            {
                1 => Math.Abs(l[0]) <= half.X && Math.Abs(l[1]) <= half.Y && Math.Abs(l[2]) <= half.Z,
                2 or 5 => l[0] * l[0] + l[1] * l[1] + l[2] * l[2] < half.X * half.X,
                3 => Math.Abs(l[0]) <= half.X && Math.Abs(l[1]) <= 1 && Math.Abs(l[2]) <= half.Z,
                _ => false,
            };
        }
    }
}
