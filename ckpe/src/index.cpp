// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "index.h"

#include <optional>
#include <set>
#include <unordered_map>
#include <utility>

namespace pvb
{
	namespace
	{
		using Row = std::pair<std::uint64_t, std::uint64_t>;

		constexpr std::string_view Magic = "bcdx";
		constexpr std::uint64_t Kind = 0x7F, CombinedMesh = 6, Tome = 7, NoTome = 8;

		std::set<Row> Rows(Bytes file)
		{
			constexpr std::size_t start = 8;
			if (Text(file, 0, Magic.size()) != Magic || (file.size() - Magic.size()) % sizeof(Row) != 4 || Read<std::uint32_t>(file, Magic.size()) != (file.size() - start) / sizeof(Row))
				throw std::runtime_error("it is not an index of cells");
			std::set<Row> out;
			for (auto at = start; at < file.size(); at += sizeof(Row))
				out.emplace(Read<std::uint64_t>(file, at), Read<std::uint64_t>(file, at + 8));
			return out;
		}
	}

	std::vector<std::byte> MergeIndex(Bytes made, Bytes earlier, const std::unordered_set<std::uint32_t>& forms)
	{
		// 0 where it is not clear
		std::unordered_map<std::uint32_t, std::uint32_t> byNumber;
		for (const auto form : forms)
			if (const auto [at, added] = byNumber.emplace(form & 0xFFFFFF, form); !added)
				at->second = 0;
		/// With the form id in the upper half as the plugin has it now
		const auto now = [&](std::uint64_t value) -> std::optional<std::uint64_t>
		{
			auto form = static_cast<std::uint32_t>(value >> 32);
			if (!forms.contains(form))
			{
				const auto found = byNumber.find(form & 0xFFFFFF);
				if (found == byNumber.end() || !found->second)
					return {};
				form = found->second;
			}
			return std::uint64_t{ form } << 32 | static_cast<std::uint32_t>(value);
		};

		auto rows = Rows(made);
		std::set<std::uint64_t> tomes;
		for (const auto& [key, _] : rows)
			if ((key & Kind) == Tome || (key & Kind) == NoTome)
				tomes.insert(key & ~Kind);
		for (const auto& [key, value] : Rows(earlier))
		{
			const auto kind = key & Kind;
			const auto at = now(key), of = kind == CombinedMesh ? now(value) : value;
			if (at && of && !((kind == Tome || kind == NoTome) && tomes.contains(*at & ~Kind)))
				rows.emplace(*at, *of);
		}

		std::vector<std::byte> out;
		const auto put = [&](const auto& value) { out.append_range(std::as_bytes(std::span(&value, 1))); };
		out.append_range(std::as_bytes(std::span(Magic)));
		put(static_cast<std::uint32_t>(rows.size()));
		for (const auto& [key, value] : rows)
		{
			put(key);
			put(value);
		}
		return out;
	}
}
