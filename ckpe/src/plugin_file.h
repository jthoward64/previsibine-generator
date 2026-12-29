// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <cstdint>
#include <functional>
#include <string>
#include <vector>

#include "mapped_file.h"

namespace pvb
{
	/// A plugin on disk. Everything throws std::runtime_error if it is damaged
	class PluginFile
	{
	public:
		/// Throws std::runtime_error if there is none, too
		explicit PluginFile(const std::filesystem::path& path);

		/// File names, in the order the first byte of its form ids counts them
		const std::vector<std::string>& Masters() const noexcept { return _masters; }

		struct Record
		{
			std::string_view Type;
			std::uint32_t Flags;
			/// By the file's own masters
			std::uint32_t Form;
			/// Of version control, like PCMB
			std::uint16_t Date;
			/// As in the file
			Bytes Data;
			mutable std::vector<std::byte> Unpacked = {};

			/// Calls with the type and contents of each field until it returns false
			void ForEachField(const std::function<bool(std::string_view, Bytes)>& call) const;

			/// The first field of a type, empty if there is none; valid as long as the record
			Bytes Field(std::string_view type) const;
		};

		/// Calls with each record in the top group of a type and in the groups in it
		void ForEach(std::string_view type, const std::function<void(const Record&)>& call) const;

	private:
		std::unique_ptr<const MappedFile> _file;
		std::vector<std::string> _masters;
	};
}
