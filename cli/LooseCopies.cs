// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Security.Cryptography;
using System.Text;
using Mutagen.Bethesda.Plugins;

namespace Pvb;

/// <summary>Loose copies of archived files in the folder a run writes to, for those the game would else take from another mod. They
/// are known by a list with a digest of each: a file that is not as listed is never replaced or deleted.</summary>
public sealed class LooseCopies(string folder, ModKey patch)
{
    private readonly string _list = Path.Combine(folder, $"{patch.FileName}.loose");

    /// <summary>The copies there are, by their paths in the folder.</summary>
    public HashSet<string> Paths { get; } = [];

    /// <summary>Removes the copies of an earlier run and writes these, each by its path in the folder. Returns the paths where a file
    /// of another origin is, which stays.</summary>
    public List<string> Replace(IEnumerable<(string Path, Func<Lent> Read)> copies)
    {
        foreach (var line in File.Exists(_list) ? File.ReadAllLines(_list) : [])
        {
            if (line.Split(' ', 2) is [var digest, var path] && Path.Combine(folder, path) is var file && File.Exists(file) && DigestOf(file) == digest)
            {
                File.Delete(file);
                RemoveEmpty(Path.GetDirectoryName(file)!);
            }
        }
        File.Delete(_list);
        var taken = new List<string>();
        var next = $"{_list}.next";
        foreach (var (path, read) in copies)
        {
            var file = Path.Combine(folder, path);
            if (File.Exists(file))
            {
                taken.Add(path);
                continue;
            }
            using (var lent = read())
            {
                using var to = File.Create(next);
                to.Write(BytesOf(lent));
                File.AppendAllText(_list, $"{Convert.ToHexString(SHA256.HashData(BytesOf(lent)))} {path}\n", new UTF8Encoding(false));
            }
            Directory.CreateDirectory(Path.GetDirectoryName(file)!);
            File.Move(next, file);
            Paths.Add(path);
        }
        return taken;
    }

    private static unsafe ReadOnlySpan<byte> BytesOf(Lent lent) => new(lent.Ptr, checked((int)lent.Len));

    private static string DigestOf(string file)
    {
        using var from = File.OpenRead(file);
        return Convert.ToHexString(SHA256.HashData(from));
    }

    private void RemoveEmpty(string directory)
    {
        while (directory.Length > folder.Length && !Directory.EnumerateFileSystemEntries(directory).Any())
        {
            Directory.Delete(directory);
            directory = Path.GetDirectoryName(directory)!;
        }
    }
}
