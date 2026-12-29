// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "plugin_file.h"

#include <format>

#include "inflate.h"

namespace pvb
{
	namespace
	{
		constexpr std::size_t HeaderSize = 24;
		constexpr std::uint32_t Compressed = 0x40000;

		/// Calls with the type and contents of each field until it returns false
		template <class F>
		void Fields(Bytes data, F&& call)
		{
			// XXXX gives the size of the field after it
			std::size_t longer = 0;
			for (std::size_t at = 0; at < data.size();)
			{
				const auto type = Text(data, at, 4);
				const std::size_t size = longer ? longer : Read<std::uint16_t>(data, at + 4);
				const auto field = Part(data, at + 6, size);
				longer = type == "XXXX" ? Read<std::uint32_t>(field, 0) : 0;
				if (!call(type, field))
					return;
				at += 6 + size;
			}
		}
	}

	PluginFile::PluginFile(const std::filesystem::path& path) :
		_file(MappedFile::Open(path))
	{
		if (!_file)
			throw std::runtime_error(std::format("{} is not in the Data folder", path.filename().string()));
		const auto data = _file->Data();
		if (Text(data, 0, 4) != "TES4")
			throw std::runtime_error("it is no plugin");
		Fields(Part(data, HeaderSize, Read<std::uint32_t>(data, 4)), [&](std::string_view type, Bytes field)
		{
			if (type == "MAST")
			{
				const auto name = Text(field, 0, field.size());
				_masters.emplace_back(name.substr(0, name.find('\0')));
			}
			return true;
		});
	}

	void PluginFile::Record::ForEachField(const std::function<bool(std::string_view, Bytes)>& call) const
	{
		if (Flags & Compressed && Unpacked.empty())
		{
			Unpacked.resize(Read<std::uint32_t>(Data, 0));
			Inflate(Data.subspan(4), Unpacked);
		}
		Fields(Flags & Compressed ? Bytes(Unpacked) : Data, call);
	}

	Bytes PluginFile::Record::Field(std::string_view type) const
	{
		Bytes found;
		ForEachField([&](std::string_view t, Bytes field)
		{
			if (t == type)
				found = field;
			return t != type;
		});
		return found;
	}

	void PluginFile::ForEach(std::string_view type, const std::function<void(const Record&)>& call) const
	{
		const auto data = _file->Data();
		for (std::size_t at = HeaderSize + Read<std::uint32_t>(data, 4); at < data.size();)
		{
			// the size of a group is with its header, that of a record without
			const std::size_t size = Read<std::uint32_t>(data, at + 4);
			if (Text(data, at, 4) != "GRUP" || size < HeaderSize)
				throw std::runtime_error("a group is damaged");
			if (Text(data, at + 8, 4) == type)
			{
				const auto group = Part(data, at + HeaderSize, size - HeaderSize);
				for (std::size_t in = 0; in < group.size();)
				{
					const auto kind = Text(group, in, 4);
					in += HeaderSize;
					if (kind == "GRUP")
						continue;
					const std::size_t length = Read<std::uint32_t>(group, in - 20);
					const auto flags = Read<std::uint32_t>(group, in - 16);
					call({ kind, flags, Read<std::uint32_t>(group, in - 12), Read<std::uint16_t>(group, in - 8), Part(group, in, length) });
					in += length;
				}
			}
			at += size;
		}
	}
}
