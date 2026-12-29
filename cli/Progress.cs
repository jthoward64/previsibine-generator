// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

namespace Pvb;

/// <summary>Tells how far a build is, in lines of a kind, how many are done and how many there are to be, by tabs. Safe to use from many
/// threads.</summary>
public sealed class Progress
{
    private readonly TextWriter _to;
    private readonly int[] _done = new int[2];
    private readonly (string Kind, int Total)[] _of;

    /// <param name="cells">Those whose combined meshes are built.</param>
    public Progress(TextWriter to, int cells, int tomes)
    {
        _to = to;
        _of = [("cells", cells), ("tomes", tomes)];
        Tell(0);
        Tell(1);
    }

    /// <summary>Takes note of a file by its name: a cell with combined meshes has one for its collision, whatever else it has.</summary>
    public void Done(string file)
    {
        var kind = OutputFolder.IsPs4(file) ? -1 : file.EndsWith("_physics.nif", StringComparison.OrdinalIgnoreCase) ? 0 : file.EndsWith(".uvd", StringComparison.OrdinalIgnoreCase) ? 1 : -1;
        if (kind < 0)
        {
            return;
        }
        lock (_done)
        {
            _done[kind]++;
            Tell(kind);
        }
    }

    private void Tell(int kind)
    {
        _to.WriteLine($"{_of[kind].Kind}\t{_done[kind]}\t{_of[kind].Total}");
        _to.Flush();
    }
}
