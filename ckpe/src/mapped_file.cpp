// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "mapped_file.h"

#include <windows.h>

#include <format>

namespace pvb
{
	namespace
	{
		using Handle = std::unique_ptr<void, decltype([](HANDLE handle) { CloseHandle(handle); })>;
	}

	std::unique_ptr<const MappedFile> MappedFile::Open(const std::filesystem::path& path)
	{
		const auto fail = [&]
		{
			throw std::runtime_error(std::format("{} cannot be read, error {}", path.filename().string(), GetLastError()));
		};
		const auto opened = CreateFileW(path.c_str(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING, 0, nullptr);
		if (opened == INVALID_HANDLE_VALUE)
		{
			if (const auto error = GetLastError(); error != ERROR_FILE_NOT_FOUND && error != ERROR_PATH_NOT_FOUND)
				fail();
			return nullptr;
		}
		const Handle file(opened);
		LARGE_INTEGER size{};
		if (!GetFileSizeEx(file.get(), &size))
			fail();
		// an empty file has no mapping
		if (size.QuadPart == 0)
			return std::unique_ptr<const MappedFile>(new MappedFile({}));
		const Handle mapping(CreateFileMappingW(file.get(), nullptr, PAGE_READONLY, 0, 0, nullptr));
		const auto view = mapping ? MapViewOfFile(mapping.get(), FILE_MAP_READ, 0, 0, 0) : nullptr;
		if (!view)
			fail();
		return std::unique_ptr<const MappedFile>(new MappedFile({ static_cast<const std::byte*>(view), static_cast<std::size_t>(size.QuadPart) }));
	}

	MappedFile::~MappedFile()
	{
		if (!_data.empty())
			UnmapViewOfFile(_data.data());
	}
}
