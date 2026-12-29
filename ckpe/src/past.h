// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <cstdint>
#include <filesystem>
#include <memory>
#include <span>
#include <string>
#include <unordered_set>
#include <vector>

#include "bytes.h"
#include "mapped_file.h"

namespace pvb
{
	/// What the builds of a plugin left, kept in a folder beside the CK
	class Past
	{
	public:
		explicit Past(std::string plugin) : _plugin(std::move(plugin)) {}

		/// PvbOutput::state of the last one; null if there is none
		std::unique_ptr<const MappedFile> State() const;
		void Save(Bytes state) const;

		/// Cells by the lower 24 bits of their form ids
		using CellSet = std::unordered_set<std::uint32_t>;

		/// Takes note of files a build made in the Data folder, and removes those of earlier ones that nothing uses any more: of the
		/// cells `remade`, combined meshes not in `used`, and all files of cells other than `cells`. What has changed since, or is
		/// also of another plugin, stays. Paths are relative to the Data folder. Returns how many it removed
		std::size_t Update(std::span<const std::filesystem::path> made, const std::unordered_set<std::string>& used, const CellSet& remade, const CellSet& cells) const;

		/// A path as in `used`
		static std::string Key(const std::filesystem::path& path);

	private:
		std::filesystem::path File(std::string_view extension) const;

		std::string _plugin;
	};
}
