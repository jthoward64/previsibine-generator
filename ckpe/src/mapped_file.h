// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <filesystem>
#include <memory>

#include "bytes.h"

namespace pvb
{
	/// A file in memory, for reading
	class MappedFile
	{
	public:
		/// Null if there is none; throws std::runtime_error if it cannot be read
		static std::unique_ptr<const MappedFile> Open(const std::filesystem::path& path);

		~MappedFile();
		MappedFile(const MappedFile&) = delete;
		MappedFile& operator=(const MappedFile&) = delete;

		Bytes Data() const noexcept { return _data; }

	private:
		explicit MappedFile(Bytes data) noexcept : _data(data) {}

		Bytes _data;
	};
}
