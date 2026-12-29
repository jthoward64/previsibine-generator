// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Collections.Concurrent;
using System.Diagnostics.CodeAnalysis;
using Mutagen.Bethesda;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Mutagen.Bethesda.Plugins.Records;

namespace Pvb;

/// <summary>The last version of each record in a load order. Those of a type are read at once, on many threads, when one is
/// first asked for: Mutagen's link cache reads one plugin after another, and lets one thread in at a time.</summary>
public sealed class Winners(IReadOnlyList<IFallout4ModGetter> mods)
{
    private readonly ConcurrentDictionary<Type, Lazy<Dictionary<FormKey, IMajorRecordGetter>>> _types = [];

    /// <summary>Reads types that many threads are about to ask for: those would wait for one of them, and leave it none to read on.</summary>
    public void Read(params ReadOnlySpan<Type> types)
    {
        foreach (var type in types)
        {
            Of(type);
        }
    }

    /// <param name="type">Of the record, or an interface that records of several types have.</param>
    public bool TryResolve(FormKey key, Type type, [NotNullWhen(true)] out IMajorRecordGetter? record) => Of(type).TryGetValue(key, out record);

    public bool TryResolve<T>(FormKey key, [NotNullWhen(true)] out T? record)
        where T : class, IMajorRecordGetter
    {
        record = Of(typeof(T)).GetValueOrDefault(key) as T;
        return record is not null;
    }

    public IEnumerable<T> All<T>()
        where T : class, IMajorRecordGetter => Of(typeof(T)).Values.Cast<T>();

    private Dictionary<FormKey, IMajorRecordGetter> Of(Type type) => _types.GetOrAdd(type, t => new(() => Read(t))).Value;

    private Dictionary<FormKey, IMajorRecordGetter> Read(Type type)
    {
        var winners = new Dictionary<FormKey, IMajorRecordGetter>();
        foreach (var record in Each.Of(mods, m => LoadOrder.Guarded(m.ModKey, () => m.EnumerateMajorRecords(type).ToList())).SelectMany(r => r))
        {
            winners[record.FormKey] = record;
        }
        return winners;
    }
}
