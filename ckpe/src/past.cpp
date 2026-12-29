// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "past.h"

#include <charconv>
#include <format>
#include <fstream>
#include <map>
#include <optional>

#include "load_order.h"

namespace pvb
{
	namespace
	{
		constexpr std::string_view ListExtension = ".files", StateExtension = ".tomes";

		std::filesystem::path Folder() { return CkFolder() / "pvb-builds"; }

		/// Size and time of the last change, empty if there is no such file
		std::string Stamp(const std::filesystem::path& file)
		{
			std::error_code error;
			const auto size = std::filesystem::file_size(file, error);
			if (error)
				return {};
			const auto time = std::filesystem::last_write_time(file, error);
			return error ? std::string() : std::format("{} {}", size, time.time_since_epoch().count());
		}

		/// Stamps by path, a line each, with a tab between
		std::map<std::string, std::string> ReadList(const std::filesystem::path& file)
		{
			std::map<std::string, std::string> out;
			std::ifstream from(file, std::ios::binary);
			for (std::string line; std::getline(from, line);)
				if (const auto tab = line.find('\t'); tab != line.npos)
					out.insert_or_assign(line.substr(tab + 1), line.substr(0, tab));
			return out;
		}

		/// The cell a combined mesh or a tome is named for
		std::optional<std::uint32_t> CellOf(std::string_view key)
		{
			const auto name = key.substr(key.rfind('/') + 1);
			std::uint32_t cell = 0;
			const auto [end, error] = std::from_chars(name.data(), name.data() + name.size(), cell, 16);
			return error == std::errc() && end == name.data() + 8 ? std::optional(cell) : std::nullopt;
		}

		void WriteWhole(const std::filesystem::path& file, Bytes data)
		{
			std::filesystem::create_directories(file.parent_path());
			std::ofstream to(file, std::ios::binary);
			to.write(reinterpret_cast<const char*>(data.data()), static_cast<std::streamsize>(data.size()));
			to.close();
			if (!to)
				throw std::runtime_error(std::format("{} could not be written", file.string()));
		}
	}

	std::string Past::Key(const std::filesystem::path& path)
	{
		const auto text = path.generic_u8string();
		std::string out(text.begin(), text.end());
		for (auto& c : out)
			if (c >= 'A' && c <= 'Z')
				c += 'a' - 'A';
		return out;
	}

	std::filesystem::path Past::File(std::string_view extension) const
	{
		return Folder() / (_plugin + std::string(extension));
	}

	std::unique_ptr<const MappedFile> Past::State() const { return MappedFile::Open(File(StateExtension)); }

	void Past::Save(Bytes state) const { WriteWhole(File(StateExtension), state); }

	std::size_t Past::Update(std::span<const std::filesystem::path> made, const std::unordered_set<std::string>& used, const CellSet& remade, const CellSet& cells) const
	{
		const auto data = CkFolder() / "Data";
		const auto own = File(ListExtension);
		auto list = ReadList(own);
		for (const auto& path : made)
			list.insert_or_assign(Key(path), Stamp(data / path));

		std::unordered_set<std::string> others;
		std::error_code ignored;
		for (const auto& file : std::filesystem::directory_iterator(Folder(), ignored))
			if (file.path().extension() == ListExtension && file.path() != own)
				for (const auto& [key, _] : ReadList(file.path()))
					others.insert(key);

		const auto removed = std::erase_if(list, [&](const auto& entry)
		{
			const auto& [key, stamp] = entry;
			const auto cell = CellOf(key);
			const bool mesh = key.contains("/precombined/");
			if (!cell || used.contains(key) || !((mesh && remade.contains(*cell)) || !cells.contains(*cell)))
				return false;
			const std::filesystem::path file = data / std::u8string(key.begin(), key.end());
			return !others.contains(key) && Stamp(file) == stamp && std::filesystem::remove(file, ignored);
		});

		std::string text;
		for (const auto& [key, stamp] : list)
			text += stamp + '\t' + key + '\n';
		WriteWhole(own, std::as_bytes(std::span(text)));
		return removed;
	}
}
