// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <filesystem>
#include <string>
#include <unordered_map>
#include <vector>

#include "api.h"
#include "first_failure.h"
#include "load_order.h"
#include "mapped_file.h"

namespace pvb
{
	/// The files of the Data folder as the game resolves them: a loose file over any archive, a later archive over an earlier one.
	/// Archives are every "Fallout4 - *.ba2" by name but Nvflex, which the game's default settings do not list, then
	/// "- Main.ba2" and "- Textures.ba2" of each plugin in load order
	class GameFiles
	{
	public:
		/// Throws std::runtime_error if an archive cannot be read
		explicit GameFiles(const LoadOrder& order);

		/// Valid as long as this is
		PvbAssets Assets();

		/// The first error of a read, empty for none
		std::string Failure() const { return _failure.Reason(); }

	private:
		struct Packed
		{
			Bytes Archive;
			/// Of its record in the index
			std::size_t At;
			bool Texture;
		};

		void Add(const std::filesystem::path& archive);
		bool Read(PvbStr path, PvbBytes& out) const;
		static bool Unpack(const Packed& file, PvbBytes& out);

		std::filesystem::path _folder;
		std::vector<std::unique_ptr<const MappedFile>> _archives;
		/// By path in lower case
		std::unordered_map<std::string, Packed> _packed;
		FirstFailure _failure;
	};

	/// Lends a file on disk, and false if there is none; throws std::runtime_error if it cannot be read
	bool Lend(const std::filesystem::path& path, PvbBytes& out);

	/// PvbAssets::release of what Lend and GameFiles lend
	void Release(void* ctx, PvbBytes bytes);

	std::filesystem::path PathOf(PvbStr path);
}
