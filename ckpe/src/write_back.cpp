// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "write_back.h"

#include <windows.h>

#include <span>
#include <unordered_set>

#include <CKPE.Logger.h>
#include <CKPE.Utils.h>
#include <EditorAPI/T/TESObjectCELL.h>

namespace pvb
{
	using namespace CKPE;
	using CKPE::Fallout4::EditorAPI::Forms::TESObjectCELL;

	namespace
	{
		template <class T>
		T& At(void* base, std::size_t offset)
		{
			return *reinterpret_cast<T*>(static_cast<char*>(base) + offset);
		}

		// what CKPE has no names for, in 1.10.162
		constexpr std::size_t FormFlags = 0x10, FormDate = 0x20, CellExtraData = 0x58, CellPrevisDate = 0x16C, CellCombinedDate = 0x16E;
		constexpr std::uint32_t NoPrevis = 0x80;
		constexpr std::uint8_t PrevisRefs = 0x15, CombinedRefs = 0xC6;
		constexpr std::size_t RefsTable = 0x20, TableEntries = 0x28, CombinedKeys = 0x50;

		template <class F>
		F* Function(std::uintptr_t rva)
		{
			return reinterpret_cast<F*>(reinterpret_cast<std::uintptr_t>(GetModuleHandleA(nullptr)) + rva);
		}

		/// The functions with which the CK fills these lists from a record
		struct Functions
		{
			void* (*Allocate)(std::size_t size) = Function<void*(std::size_t)>(0xA5830);
			void* (*Find)(void* extras, std::uint8_t type) = Function<void*(void*, std::uint8_t)>(0x142F10);
			void (*Add)(void* extras, void* extra) = Function<void(void*, void*)>(0x1422A0);

			void* (*MakePrevis)(void* memory, std::uint32_t count) = Function<void*(void*, std::uint32_t)>(0x772CF0);
			void (*ClearPrevis)(void* previs) = Function<void(void*)>(0x779E60);
			void (*InsertPrevis)(void* table, const std::uint32_t* id, const std::uint32_t* same) =
				Function<void(void*, const std::uint32_t*, const std::uint32_t*)>(0x77D370);

			void* (*MakeCombined)(void* memory, std::uint32_t pairs, std::uint32_t keys) = Function<void*(void*, std::uint32_t, std::uint32_t)>(0x772230);
			void (*ClearCombined)(void* combined) = Function<void(void*)>(0x779C60);
			void (*AddKey)(void* keys, const std::uint32_t* key) = Function<void(void*, const std::uint32_t*)>(0x1F5620);
			void (*Hash)(std::uint32_t* out, std::uint32_t id, std::uint32_t seed) = Function<void(std::uint32_t*, std::uint32_t, std::uint32_t)>(0x2008CC0);
			/// False if the table is full
			bool (*InsertPair)(void* table, void* entries, std::uint32_t hash, const std::uint32_t* id, const std::uint32_t* key, void* out) =
				Function<bool(void*, void*, std::uint32_t, const std::uint32_t*, const std::uint32_t*, void*)>(0x12C030);
			void (*Grow)(void* table) = Function<void(void*)>(0x12EBA0);
		};

		void Write(TESObjectCELL& interior, const PvbCellOut& made, const FileIds& ids, std::uint16_t date)
		{
			const Functions ck;
			interior.MarkAsChanged(true);
			At<std::uint16_t>(&interior, FormDate) = date;
			const auto extras = At<void*>(&interior, CellExtraData);

			auto previs = ck.Find(extras, PrevisRefs);
			const bool culled = previs != nullptr;
			if (previs)
				ck.ClearPrevis(previs);
			else
			{
				previs = ck.MakePrevis(ck.Allocate(0x50), static_cast<std::uint32_t>(made.physics_count));
				ck.Add(extras, previs);
			}
			// the CK leaves these ids as a file has them
			for (const auto& id : std::span(made.physics, made.physics_count))
				ck.InsertPrevis(&At<char>(previs, RefsTable), &id, &id);
			// an empty list is not saved, and the game then keeps that of an earlier plugin
			if (constexpr std::uint32_t none = 0; culled && !made.physics_count)
				ck.InsertPrevis(&At<char>(previs, RefsTable), &none, &none);

			auto combined = ck.Find(extras, CombinedRefs);
			if (combined)
				ck.ClearCombined(combined);
			else
			{
				std::size_t pairs = 0;
				for (const auto& mesh : std::span(made.meshes, made.mesh_count))
					pairs += mesh.ref_count;
				combined = ck.MakeCombined(ck.Allocate(0x68), static_cast<std::uint32_t>(pairs), static_cast<std::uint32_t>(made.mesh_count));
				ck.Add(extras, combined);
			}
			const auto table = &At<char>(combined, RefsTable);
			std::unordered_set<std::uint32_t> held;
			for (const auto& mesh : std::span(made.meshes, made.mesh_count))
			{
				ck.AddKey(&At<char>(combined, CombinedKeys), &mesh.key);
				for (const auto ref : std::span(mesh.refs, mesh.ref_count))
				{
					const auto id = ids.ToLoadOrder(ref).value_or(0);
					held.insert(id);
					std::uint32_t hash;
					ck.Hash(&hash, id, 0);
					std::uint64_t out[2];
					while (!ck.InsertPair(table, At<void*>(table, TableEntries), hash, &id, &mesh.key, out))
						ck.Grow(table);
				}
			}

			// the game drops the combined meshes of a cell for one of its own references that is undated or later than they are
			constexpr std::uint32_t slot = 0xFF000000;
			for (const auto ref : std::span(interior.GetItems(), interior.GetItemCount()))
				if (ref && held.contains(ref->GetFormID()) && (ref->GetFormID() & slot) == (interior.GetFormID() & slot))
					if (auto& own = At<std::uint16_t>(ref, FormDate); own == 0 || own > date)
					{
						ref->MarkAsChanged(true);
						own = date;
					}

			At<std::uint32_t>(&interior, FormFlags) &= ~NoPrevis;
			At<std::uint16_t>(&interior, CellCombinedDate) = date;
			At<std::uint16_t>(&interior, CellPrevisDate) = date;
		}
	}

	std::uint16_t Today()
	{
		SYSTEMTIME now;
		GetLocalTime(&now);
		return static_cast<std::uint16_t>((now.wYear - 2000) << 9 | now.wMonth << 5 | now.wDay);
	}

	bool WriteBack(TESObjectCELL& interior, const PvbCellOut& made, const FileIds& ids, std::uint16_t date) noexcept
	{
		__try
		{
			Write(interior, made, ids, date);
			return true;
		}
		__except (EXCEPTION_EXECUTE_HANDLER)
		{
			_ERROR("[pvb] exception %08X while writing to a cell", GetExceptionCode());
			return false;
		}
	}
}
