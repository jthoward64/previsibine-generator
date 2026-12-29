// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Collections.Concurrent;
using System.Runtime.ExceptionServices;

namespace Pvb;

public static class Each
{
    /// <summary>What <paramref name="make"/> gives for each item, made on many threads, in the order of the items. Throws the first
    /// exception as it was thrown.</summary>
    public static List<TTo> Of<T, TTo>(IEnumerable<T> items, Func<T, TTo> make)
    {
        try
        {
            // one at a time, as plugins and cells differ much in size
            return Partitioner.Create(items, EnumerablePartitionerOptions.NoBuffering).AsParallel().AsOrdered().Select(make).ToList();
        }
        catch (AggregateException e)
        {
            ExceptionDispatchInfo.Throw(e.Flatten().InnerExceptions[0]);
            throw;
        }
    }
}
