// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "write_back.h"

#include <windows.h>

#include <span>

#include <CKPE.Common.Relocation.h>
#include <CKPE.Utils.h>
#include <EditorAPI/IDs.h>
#include <EditorAPI/T/TESObjectCELL.h>

#include "guard.h"

namespace pvb
{
	using namespace CKPE;
	using namespace CKPE::Fallout4::EditorAPI;
	using Forms::TESForm;
	using Forms::TESObjectCELL;

	namespace
	{
		template <class T>
		T& At(void* base, std::size_t offset)
		{
			return *reinterpret_cast<T*>(static_cast<char*>(base) + offset);
		}

		// what CKPE has no names for, in 1.10.162
		constexpr std::size_t FormFlags = 0x10, FormDate = 0x20, CellExtraData = 0x58, CellTomeOf = 0x168, CellPrevisDate = 0x16C, CellCombinedDate = 0x16E;
		constexpr std::uint32_t NoPrevis = 0x80, NoTomeOf = 0xFFFFFFFF;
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

		void WriteCombined(TESObjectCELL& cell, const PvbCellOut& made, const FileIds& ids, std::uint16_t date)
		{
			const Functions ck;
			const auto extras = At<void*>(&cell, CellExtraData);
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

			// the game drops the combined meshes of a cell for its land or one of its own references that is undated or later than
			// they are. In an exterior it gets over those of plugins before this one
			const auto redate = [&](TESForm* form)
			{
				constexpr std::uint32_t slot = 0xFF000000;
				if (!form || (form->GetFormID() & slot) != (cell.GetFormID() & slot) || (!cell.HasInterior() && !form->HasModified()))
					return;
				if (auto& own = At<std::uint16_t>(form, FormDate); own == 0 || own > date)
				{
					form->MarkAsChanged(true);
					own = date;
				}
			};
			const auto find = Common::Relocation<TESForm* (*)(std::uint32_t)>(IDs::Functions::TESForm__GetFormByNumericID).Get();
			const auto insert = [&](std::uint32_t id, std::uint32_t key)
			{
				std::uint32_t hash;
				ck.Hash(&hash, id, 0);
				std::uint64_t out[2];
				while (!ck.InsertPair(table, At<void*>(table, TableEntries), hash, &id, &key, out))
					ck.Grow(table);
			};
			for (const auto& mesh : std::span(made.meshes, made.mesh_count))
			{
				ck.AddKey(&At<char>(combined, CombinedKeys), &mesh.key);
				for (const auto ref : std::span(mesh.refs, mesh.ref_count))
				{
					const auto id = ids.ToLoadOrder(ref).value_or(0);
					redate(find(id));
					insert(id, mesh.key);
				}
			}
			// an empty list is not saved, and the game then keeps that of an earlier plugin
			if (!made.mesh_count)
				insert(0, 0);
			redate(reinterpret_cast<TESForm*>(cell.GetLandspace()));
			At<std::uint16_t>(&cell, CellCombinedDate) = date;
		}

		// the CK leaves the ids in XPRI and RVIS as a file has them
		void WritePrevis(TESObjectCELL& cell, const PvbCellOut& made, std::uint16_t date, bool unmark)
		{
			const Functions ck;
			const auto extras = At<void*>(&cell, CellExtraData);
			auto previs = ck.Find(extras, PrevisRefs);
			if (previs)
				ck.ClearPrevis(previs);
			else if (made.has_physics)
			{
				previs = ck.MakePrevis(ck.Allocate(0x50), static_cast<std::uint32_t>(made.physics_count));
				ck.Add(extras, previs);
			}
			At<std::uint16_t>(&cell, CellPrevisDate) = made.has_physics ? date : 0;
			At<std::uint32_t>(&cell, CellTomeOf) = made.has_tome_of ? made.in_tome_of : NoTomeOf;
			if (!made.has_physics)
			{
				// without the flag the game loads a tome by the cell's name
				At<std::uint32_t>(&cell, FormFlags) |= NoPrevis;
				return;
			}
			for (const auto& id : std::span(made.physics, made.physics_count))
				ck.InsertPrevis(&At<char>(previs, RefsTable), &id, &id);
			// as for combined meshes
			if (constexpr std::uint32_t none = 0; !made.physics_count)
				ck.InsertPrevis(&At<char>(previs, RefsTable), &none, &none);
			if (unmark)
				At<std::uint32_t>(&cell, FormFlags) &= ~NoPrevis;
		}
	}

	std::uint16_t Today()
	{
		SYSTEMTIME now;
		GetLocalTime(&now);
		return static_cast<std::uint16_t>((now.wYear - 2000) << 9 | now.wMonth << 5 | now.wDay);
	}

	bool WriteBack(Cell& cell, const PvbCellOut& made, const FileIds& ids, std::uint16_t date, bool unmark) noexcept
	{
		return Guarded("writing to a cell", [&]
		{
			cell.MarkAsChanged(true);
			At<std::uint16_t>(&cell, FormDate) = date;
			if (made.has_combined)
				WriteCombined(cell, made, ids, date);
			WritePrevis(cell, made, date, unmark);
		});
	}
}
