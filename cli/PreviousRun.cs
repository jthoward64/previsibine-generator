// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using Mutagen.Bethesda.Plugins;

namespace Pvb;

/// <summary>What an earlier run left in an output folder.</summary>
public sealed class PreviousRun(string output, byte[] state)
{
    public byte[] State => state;

    /// <summary>The name of the state in the output folder.</summary>
    public static string FileOf(ModKey plugin) => $"{plugin.FileName}.tomes";

    /// <summary>Null when there is none.</summary>
    public static PreviousRun? In(string output, ModKey plugin)
    {
        var path = Path.Combine(output, FileOf(plugin));
        return File.Exists(path) ? new PreviousRun(output, File.ReadAllBytes(path)) : null;
    }

    /// <summary>A file the run made, or null when it is gone.</summary>
    public byte[]? Read(string path)
    {
        path = Path.Combine(output, path.Replace('\\', Path.DirectorySeparatorChar));
        return File.Exists(path) ? File.ReadAllBytes(path) : null;
    }
}
