// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "snapshot.h"

#include <cmath>
#include <format>
#include <string>

namespace pvb
{
	namespace
	{
		std::string_view Text(PvbStr s)
		{
			return { reinterpret_cast<const char*>(s.ptr), s.len };
		}

		std::string Float(float v)
		{
			return std::isnan(v) ? "nan" : std::format("{}", v);
		}

		template <class T, class F>
		std::string Join(const T* items, std::size_t count, char between, F&& text)
		{
			std::string out;
			for (std::size_t i = 0; i < count; i++)
			{
				if (i)
					out += between;
				out += text(items[i]);
			}
			return out;
		}

		template <std::size_t N>
		std::string Floats(const float (&v)[N])
		{
			return Join(v, N, ' ', Float);
		}

		std::string Ids(const std::uint32_t* v, std::size_t count)
		{
			return Join(v, count, ' ', [](std::uint32_t id) { return std::format("{:08X}", id); });
		}

		std::string Swap(const PvbSubstitution* v, std::size_t count)
		{
			return Join(v, count, ';', [](const PvbSubstitution& s) { return std::format("{}={}={}", Text(s.from), Text(s.to), Float(s.remap)); });
		}
	}

	std::string Dump(const PvbCell& cell)
	{
		std::string out;
		out += std::format("cell\t{:08X}\t{}\t{}\t{:08X}\t{}\t{}\t{}\t{:08X}\t{}\t{}\n", cell.form_id, Text(cell.plugin), cell.exterior, cell.worldspace_id,
			Text(cell.worldspace_plugin), cell.grid_x, cell.grid_y, cell.land_id, Float(cell.land_offset), Float(cell.default_land));
		if (cell.land_deltas)
			out += std::format("land\t{}\n", Join(cell.land_deltas, 33 * 33, ' ', [](int delta) { return std::to_string(delta); }));
		out += std::format("# occlusion threshold\t{}\n", Float(cell.threshold));
		out += std::format("physics\t{}\n", Ids(cell.physics, cell.physics_count));
		out += std::format("combined\t{}\n", Ids(cell.combined, cell.combined_count));
		for (const auto& m : std::span(cell.markers, cell.marker_count))
			out += std::format("marker\t{:08X}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n", m.form_id, m.portal, m.master, Floats(m.pos), Floats(m.rot), Float(m.scale),
				Floats(m.half_extents), Ids(m.linked, m.linked_count));
		for (const auto& r : std::span(cell.refs, cell.ref_count))
		{
			out += std::format("ref\t{:08X}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:08X}\t{:08X}\t{:02X}\t{}\t{:08X}\t{}\n", r.form_id, r.kind, Text(r.model), Float(r.remap),
				Floats(r.leaf), Floats(r.pos), Floats(r.rot), Float(r.scale), Floats(r.obnd), r.ref_flags, r.base_flags, r.facts, Ids(r.linked, r.linked_count),
				r.room, Swap(r.swap, r.swap_count));
			for (const auto& p : std::span(r.parts, r.part_count))
				out += std::format("part\t{:08X}\t{}\t{}\t{}\t{}\n", r.form_id, Text(p.model), Float(p.remap), Swap(p.swap, p.swap_count),
					Join(p.placements, p.placement_count, ';', [](const PvbPlacement& at) { return std::format("{} {} {}", Floats(at.pos), Floats(at.rot), Float(at.scale)); }));
		}
		return out;
	}
}
