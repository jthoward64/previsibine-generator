// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using Mutagen.Bethesda.Plugins.Records;

namespace Pvb;

/// <summary>Dates as PCMB, VISI and the version control field of a record's header have them.</summary>
public static class Dates
{
    public static ushort Of(DateTime day) => (ushort)((day.Year - 2000) << 9 | day.Month << 5 | day.Day);

    /// <summary>Whether a record of a cell makes the game drop combined meshes of that date.</summary>
    public static bool IsLate(IMajorRecordGetter record, ushort combined) => (ushort)record.VersionControl is var date && (date == 0 || date > combined);
}
