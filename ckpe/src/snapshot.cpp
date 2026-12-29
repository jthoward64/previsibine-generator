// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "snapshot.h"

#include "plugin_file.h"

#include <windows.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <limits>
#include <map>
#include <optional>
#include <stdexcept>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include <CKPE.Common.RTTI.h>
#include <CKPE.Common.Relocation.h>
#include <CKPE.Logger.h>
#include <CKPE.Utils.h>
#include <EditorAPI/B/BGSDefaultObject.h>
#include <EditorAPI/B/BGSKeywordForm.h>
#include <EditorAPI/B/BGSListForm.h>
#include <EditorAPI/B/BGSMaterialSwap.h>
#include <EditorAPI/B/BGSModelMaterialSwap.h>
#include <EditorAPI/B/BGSPrimitive.h>
#include <EditorAPI/B/BGSStaticCollection.h>
#include <EditorAPI/B/BSExtraData.h>
#include <EditorAPI/IDs.h>
#include <EditorAPI/T/TESDataHandler.h>
#include <EditorAPI/T/TESObjectCELL.h>
#include <EditorAPI/T/TESObjectREFR.h>
#include <EditorAPI/T/TESObjectSTAT.h>

namespace pvb
{
	using namespace CKPE;
	using namespace CKPE::Fallout4;
	using namespace CKPE::Fallout4::EditorAPI;
	using namespace CKPE::Fallout4::EditorAPI::Forms;

	namespace
	{
		constexpr float None = std::numeric_limits<float>::quiet_NaN();
		constexpr float NoRemap = std::numeric_limits<float>::max();
		// TESForm flags that are not of the record
		constexpr std::uint32_t RuntimeFlags = 0x1 | 0x2 | 0x8;
		// the CK's own helpers, such as the arrow at a load door; never saved
		constexpr std::uint32_t Temporary = 0x4000;
		constexpr std::uint32_t Deleted = 0x20, InitiallyDisabled = 0x800;

		template <class T>
		const T& At(const void* base, std::size_t offset)
		{
			return *reinterpret_cast<const T*>(static_cast<const char*>(base) + offset);
		}

		// what CKPE has no names for, in 1.10.162
		constexpr std::size_t FormFlags = 0x10;
		constexpr std::size_t CellExtraData = 0x58;
		constexpr std::size_t RefExtraData = 0x110;
		constexpr std::size_t ExtraNext = 0x08, ExtraType = 0x12, ExtraPayload = 0x18;
		constexpr std::size_t RecipeCreated = 0x88;
		constexpr std::size_t SwapTable = 0x28;
		constexpr std::uintptr_t GameVM = 0x6D51C48, ScriptDataSize = 0x295AAE0;
		// 24 bytes for each form type, the first a pointer to its name, such as STAT
		constexpr std::uintptr_t FormTypes = 0x454DA68;

		/// Of BGSMaterialSwap, by original material
		struct Replacement
		{
			BSFixedString Material;
			float Remap;
		};
		using Substitutions = BSTHashMap<BSFixedString, Replacement, std::hash<const void*>>;

		/// BSTSmallArray of one
		struct Links
		{
			struct Link
			{
				const TESForm* Keyword;
				const TESForm* Ref;
			};

			std::uint32_t Capacity;	 // top bit: held in place
			union
			{
				Link Own;
				const Link* Many;
			};
			std::uint32_t Count;

			std::span<const Link> All() const { return { Capacity >> 31 ? &Own : Many, Count }; }
		};
		static_assert(sizeof(Links) == 0x20);

		/// Of XRMR and XLRM
		struct RoomData
		{
			struct Node
			{
				std::uint32_t Handle;
				const Node* Next;
			} Linked;
			std::uint8_t Flags;
		};

		/// Placements of one part of a collection
		struct Placements
		{
			PvbPlacement At;
			const Placements* Next;
		};
		static_assert(offsetof(Placements, Next) == 0x20);

		/// The first extra data of a type
		const void* Extra(const void* list, BSExtraData::EXTRA_DATA_TYPE type)
		{
			for (auto at = list ? At<const void*>(list, 0x08) : nullptr; at; at = At<const void*>(at, ExtraNext))
				if (At<std::uint8_t>(at, ExtraType) == type)
					return at;
			return nullptr;
		}

		template <class T>
		const T* ExtraForm(const void* list, BSExtraData::EXTRA_DATA_TYPE type)
		{
			const auto extra = Extra(list, type);
			return extra ? At<const T*>(extra, ExtraPayload) : nullptr;
		}

		template <class T>
		const T* Cast(const TESForm* form, const char* name)
		{
			return static_cast<const T*>(_DYNAMIC_CAST(form, 0, "class TESForm", name));
		}

		std::uint32_t FlagsOf(const TESForm* form)
		{
			return At<std::uint32_t>(form, FormFlags) & ~RuntimeFlags;
		}

		std::string_view View(const BSFixedString& text)
		{
			const auto at = text.c_str();
			return at ? at : "";
		}

		std::uint32_t HandleOf(const TESObjectREFR* ref)
		{
			std::uint32_t handle = 0;
			Common::Relocation<std::uint32_t* (*)(std::uint32_t*, const void*)>(IDs::BSPointerHandleManagerInterface::GetCurrentHandle).Get()(&handle, ref);
			return handle;
		}

		/// Whether a save would write a VMAD, by the size it would have
		bool IsScripted(const TESForm* form)
		{
			const auto base = reinterpret_cast<std::uintptr_t>(GetModuleHandleA(nullptr));
			const auto game = *reinterpret_cast<const void* const*>(base + GameVM);
			const auto vm = At<const void*>(game, 0x18);
			const auto bindings = vtbl_call<const void*>(0x1A8, vm);
			const auto policy = vtbl_call<const void*>(0x198, vm);
			const auto handle = vtbl_call<std::uint64_t>(0x38, policy, static_cast<std::uint32_t>(form->GetFormType()), form);
			return reinterpret_cast<std::uint32_t (*)(const void*, std::uint64_t)>(base + ScriptDataSize)(bindings, handle) != 0;
		}

		PvbPlacement PlacementOf(const TESObjectREFR* ref)
		{
			const auto pos = ref->GetPosition(), rot = ref->GetRotate();
			// not GetScaleFloat, which divides: records have this product
			return { { pos.x, pos.y, pos.z }, { rot.x, rot.y, rot.z }, ref->GetScale() * 0.01f };
		}

		/// The primitive of a reference that is linked to a workbench
		struct Area
		{
			bool Enabled;
			std::uint32_t Type;
			PvbPlacement At;
			NiAPI::NiPoint3 Half;
			// the columns of X(rx) * Y(ry) * Z(rz), whose transpose takes a point into the area's own frame
			std::array<std::array<double, 3>, 3> Axes;

			Area(const TESObjectREFR* ref, const Forms::BGSPrimitive* primitive) :
				Enabled(!(FlagsOf(ref) & InitiallyDisabled)), Type(primitive->GetType()), At(PlacementOf(ref)), Half(primitive->GetRadius())
			{
				const double sx = std::sin(At.rot[0]), cx = std::cos(At.rot[0]), sy = std::sin(At.rot[1]), cy = std::cos(At.rot[1]), sz = std::sin(At.rot[2]), cz = std::cos(At.rot[2]);
				Axes = { { { cy * cz, sx * sy * cz - cx * sz, cx * sy * cz + sx * sz }, { cy * sz, sx * sy * sz + cx * cz, cx * sy * sz - sx * cz }, { -sy, sx * cy, cx * cy } } };
			}

			bool Has(double x, double y, double z) const
			{
				if (!Enabled)
					return false;
				const std::array<double, 3> d{ x - At.pos[0], y - At.pos[1], z - At.pos[2] };
				const auto along = [&](const std::array<double, 3>& axis) { return (axis[0] * d[0] + axis[1] * d[1] + axis[2] * d[2]) / At.scale; };
				const double a = along(Axes[0]), b = along(Axes[1]), c = along(Axes[2]);
				switch (Type)
				{
				case Forms::BGSPrimitive::kBox:
					return std::abs(a) <= Half.x && std::abs(b) <= Half.y && std::abs(c) <= Half.z;
				case Forms::BGSPrimitive::kSphere:
				case Forms::BGSPrimitive::kEllipsoid:
					return a * a + b * b + c * c < double(Half.x) * Half.x;
				case Forms::BGSPrimitive::kPlane:
					return std::abs(a) <= Half.x && std::abs(b) <= 1 && std::abs(c) <= Half.z;
				default:
					return false;
				}
			}
		};

		struct Bench
		{
			NiAPI::NiPoint3 At;
			std::vector<Area> Areas;
		};

		// fItemPlacementRadius:Workshop
		constexpr double BenchRadius = 5000;
	}

	/// Fills a snapshot
	class Reader
	{
	public:
		Reader(Snapshot& out, const LoadOrder& order, const FileIds* ids) :
			_out(out), _order(order), _ids(ids), _data(*Common::Relocation<const TESDataHandler*>(IDs::TESDataHandler::Instance).Get())
		{
		}

		void Read(const TESObjectCELL& interior)
		{
			const auto items = std::span(interior.GetItemsConst(), interior.GetItemCount());
			std::vector<const TESObjectREFR*> placed;
			std::ranges::copy_if(items, std::back_inserter(placed), [](auto ref) { return ref && ref->GetParent() && !(FlagsOf(ref) & Temporary); });

			ReadBenches(placed);
			auto& cell = _out._cell;
			cell = {};
			cell.form_id = Id(&interior);
			if (const auto plugin = _order.OwnerOf(interior.GetFormID()))
				cell.plugin = Text(plugin->Name);
			ReadMarkers(placed);
			ReadLists(interior, placed);

			for (const auto ref : placed)
				BaseOf(ref);
			ReadBounds();
			std::vector<PvbRef> refs;
			for (const auto ref : placed)
				if (const auto read = ReadRef(ref))
					refs.push_back(*read);
			std::tie(cell.refs, cell.ref_count) = Keep(refs);
		}

	private:
		struct Base
		{
			/// Null for one that draws nothing, as it has no model
			std::optional<PvbRef> Drawn;
			bool Made, Bench, Room, Portal;
		};

		template <class T>
		std::pair<const T*, std::size_t> Keep(const std::vector<T>& items)
		{
			if (items.empty())
				return {};
			const auto to = static_cast<T*>(_out._memory.allocate(items.size() * sizeof(T), alignof(T)));
			std::ranges::copy(items, to);
			return { to, items.size() };
		}

		PvbStr Text(std::string_view text)
		{
			if (text.empty())
				return {};
			const auto to = static_cast<std::uint8_t*>(_out._memory.allocate(text.size(), 1));
			std::ranges::copy(text, to);
			return { to, text.size() };
		}

		std::uint32_t Id(std::uint32_t form) const { return _ids && form ? _ids->FromLoadOrder(form) : form; }
		std::uint32_t Id(const TESForm* form) const { return Id(form->GetFormID()); }

		/// The bounds of bases as saved. The CK replaces those it holds with the model's of the last reference that loaded
		void ReadBounds()
		{
			std::map<std::string_view, std::unordered_map<std::uint32_t, Base*>> wanted;
			const auto types = reinterpret_cast<std::uintptr_t>(GetModuleHandleA(nullptr)) + FormTypes;
			for (auto& [form, base] : _bases)
				if (base.Drawn)
					wanted[*reinterpret_cast<const char* const*>(types + 24 * form->GetFormType())][form->GetFormID()] = &base;

			for (const auto& loaded : _order.Plugins())
			{
				try
				{
					const PluginFile file(CkFolder() / "Data" / loaded.Name);
					const FileIds ids(_order, loaded, file.Masters());
					for (const auto& [type, bases] : wanted)
						file.ForEach(type, [&](const PluginFile::Record& record)
						{
							const auto form = ids.ToLoadOrder(record.Form);
							const auto base = form ? bases.find(*form) : bases.end();
							if (base == bases.end())
								return;
							auto& bounds = base->second->Drawn->obnd;
							std::ranges::fill(bounds, None);
							if (const auto field = record.Field("OBND"); !field.empty())
								for (std::size_t i = 0; i < std::size(bounds); i++)
									bounds[i] = pvb::Read<std::int16_t>(field, i * sizeof(std::int16_t));
						});
				}
				catch (const std::exception& e)
				{
					throw std::runtime_error(loaded.Name + ": " + e.what());
				}
			}
		}

		const TESForm* DefaultObject(std::string_view name) const
		{
			for (const auto form : _data.arrDFOB)
				if (const auto id = form->GetFormEditorID(); id && name == id)
					return reinterpret_cast<const BGSDefaultObject*>(form)->form;
			return nullptr;
		}

		void ReadBenches(const std::vector<const TESObjectREFR*>& placed)
		{
			for (const auto recipe : _data.arrCOBJ)
			{
				const auto made = At<const TESForm*>(recipe, RecipeCreated);
				if (!made || FlagsOf(reinterpret_cast<const TESForm*>(recipe)) & Deleted)
					continue;
				_made.insert(made);
				if (made->GetFormType() == TESForm::ftListForm)
					for (const auto item : reinterpret_cast<const BGSListForm*>(made)->arrayOfForms)
						_made.insert(item);
			}
			_benchKeyword = DefaultObject("Workshop");
			const auto areaKeyword = DefaultObject("WorkshopLinkedPrimitiveKeyword");

			std::unordered_map<const TESForm*, std::vector<Area>> areas;
			for (const auto ref : placed)
				if (const auto primitive = PrimitiveOf(ref); primitive && areaKeyword)
					for (const auto& link : LinksOf(ref))
						if (link.Keyword == areaKeyword)
							areas[link.Ref].emplace_back(ref, primitive);
			for (const auto ref : placed)
				if (BaseOf(ref).Bench)
					_benches.push_back({ ref->GetPosition(), areas[ref] });
		}

		bool CanScrap(const Base& base, NiAPI::NiPoint3 at) const
		{
			const double x = at.x, y = at.y, z = at.z + 3.0;
			return base.Made && std::ranges::any_of(_benches, [&](const Bench& bench)
			{
				return bench.Areas.empty()
					? std::pow(x - bench.At.x, 2) + std::pow(y - bench.At.y, 2) + std::pow(z - bench.At.z, 2) <= BenchRadius * BenchRadius
					: std::ranges::any_of(bench.Areas, [&](const Area& area) { return area.Has(x, y, z); });
			});
		}

		static const void* ExtrasOf(const TESObjectREFR* ref) { return At<const void*>(ref, RefExtraData); }

		static const Forms::BGSPrimitive* PrimitiveOf(const TESObjectREFR* ref) { return ExtraForm<Forms::BGSPrimitive>(ExtrasOf(ref), BSExtraData::kPrimitive); }

		static std::span<const Links::Link> LinksOf(const TESObjectREFR* ref)
		{
			const auto extra = Extra(ExtrasOf(ref), BSExtraData::kLinkedRef);
			return extra ? At<Links>(extra, ExtraPayload).All() : std::span<const Links::Link>{};
		}

		void ReadMarkers(const std::vector<const TESObjectREFR*>& placed)
		{
			std::unordered_map<std::uint32_t, std::uint32_t> byHandle;
			std::vector<const TESObjectREFR*> found;
			for (const auto ref : placed)
				if (const auto& base = BaseOf(ref); (base.Room || base.Portal) && PrimitiveOf(ref) && !(FlagsOf(ref) & Deleted))
				{
					found.push_back(ref);
					if (const auto handle = HandleOf(ref))
						byHandle[handle] = Id(ref);
				}

			std::vector<PvbMarker> markers;
			for (const auto ref : found)
			{
				const auto place = PlacementOf(ref);
				const auto half = PrimitiveOf(ref)->GetRadius();
				PvbMarker marker{ .form_id = Id(ref), .portal = BaseOf(ref).Portal, .scale = place.scale, .half_extents = { half.x, half.y, half.z } };
				std::ranges::copy(place.pos, marker.pos);
				std::ranges::copy(place.rot, marker.rot);
				if (const auto room = ExtraForm<RoomData>(ExtrasOf(ref), BSExtraData::kRoomRefData))
				{
					marker.master = room->Flags & 1;
					std::vector<std::uint32_t> linked;
					for (auto at = &room->Linked; at; at = at->Next)
						if (const auto to = byHandle.find(at->Handle); to != byHandle.end())
							linked.push_back(to->second);
						else if (at->Handle)
							_WARNING("[pvb] room %08X is linked to %08X, which is no room of this cell", marker.form_id, at->Handle);
					std::tie(marker.linked, marker.linked_count) = Keep(linked);
				}
				markers.push_back(marker);
			}
			std::tie(_out._cell.markers, _out._cell.marker_count) = Keep(markers);
		}

		/// XPRI and XCRI
		void ReadLists(const TESObjectCELL& interior, const std::vector<const TESObjectREFR*>& placed)
		{
			auto& cell = _out._cell;
			const auto extras = At<const void*>(&interior, CellExtraData);
			const auto files = interior.GetModInfo();
			if (const auto previs = Extra(extras, BSExtraData::kCellPrevisRefs); previs && files && files->size)
			{
				std::unordered_set<std::uint32_t> here;
				for (const auto ref : placed)
					here.insert(ref->GetFormID());
				// the CK leaves the ids as the last plugin with the cell has them
				const auto last = _order.Find(files->entries[files->size - 1]);
				if (!last)
					throw std::runtime_error("the cell's last plugin is not loaded");
				const FileIds ids(_order, *last, PluginFile(CkFolder() / "Data" / last->Name).Masters());
				std::vector<std::uint32_t> physics;
				for (const auto id : At<BSTSet<std::uint32_t>>(previs, ExtraPayload))
					if (const auto form = ids.ToLoadOrder(id); form && here.contains(*form))
						physics.push_back(Id(*form));
				std::ranges::sort(physics);
				std::tie(cell.physics, cell.physics_count) = Keep(physics);
			}
			if (const auto combined = Extra(extras, BSExtraData::kCellCombinedRefs))
			{
				const auto& keys = At<BSTArray<std::uint32_t>>(combined, ExtraPayload + sizeof(BSTHashMap<std::uint32_t, std::uint32_t>));
				std::tie(cell.combined, cell.combined_count) = Keep(std::vector(keys.data(), keys.data() + keys.size()));
			}
		}

		std::span<const PvbSubstitution> SwapOf(const BGSMaterialSwap* swap)
		{
			if (!swap)
				return {};
			const auto [at, added] = _swaps.try_emplace(swap);
			if (added)
			{
				std::vector<PvbSubstitution> all;
				for (const auto& [from, to] : At<Substitutions>(swap, SwapTable))
					if (const auto a = View(from), b = View(to.Material); !a.empty() && !b.empty())
						all.push_back({ Text(a), Text(b), Remap(to.Remap) });
				const auto [items, count] = Keep(all);
				at->second = { items, count };
			}
			return at->second;
		}

		static float Remap(float index) { return index == NoRemap ? None : index; }

		static const BGSModelMaterialSwap* SwapModelOf(const TESForm* form) { return Cast<BGSModelMaterialSwap>(form, "class BGSModelMaterialSwap"); }

		static std::string_view ModelOf(const TESForm* form)
		{
			const auto model = Cast<TESModel>(form, "class TESModel");
			return model ? View(model->modelName) : "";
		}

		const Base& BaseOf(const TESObjectREFR* ref)
		{
			const TESForm* form = ref->GetParent();
			const auto [at, added] = _bases.try_emplace(form);
			if (added)
				at->second = ReadBase(form);
			return at->second;
		}

		Base ReadBase(const TESForm* form)
		{
			Base base{ .Made = _made.contains(form) };
			if (const auto keywords = Cast<BGSKeywordForm>(form, "class BGSKeywordForm"); keywords && _benchKeyword)
				base.Bench = std::ranges::contains(std::span(keywords->GetKeywords(), keywords->GetKeywordCount()), _benchKeyword, [](const void* k) { return static_cast<const TESForm*>(k); });
			const auto type = form->GetFormType();
			if (const auto name = type == TESForm::ftStatic ? form->GetFormEditorID() : nullptr)
			{
				base.Room = !strcmp(name, "RoomMarker");
				base.Portal = !strcmp(name, "PortalMarker");
			}

			const auto model = ModelOf(form);
			if (model.empty())
				return base;
			PvbRef drawn{ .kind = PVB_KIND_OTHER, .model = Text(model), .remap = None, .leaf = { 1, 1 }, .obnd = { None, None, None, None, None, None }, .base_flags = FlagsOf(form) };
			if (const auto swap = SwapModelOf(form))
			{
				drawn.remap = Remap(swap->GetColorRemapIndex());
				const auto all = SwapOf(swap->GetMaterialSwap());
				drawn.swap = all.data();
				drawn.swap_count = all.size();
			}
			if (const auto bound = Cast<TESBoundObject>(form, "class TESBoundObject"))
			{
				const auto min = bound->GetBoundMin(), max = bound->GetBoundMax();
				std::ranges::copy(std::array<float, 6>{ float(min.x), float(min.y), float(min.z), float(max.x), float(max.y), float(max.z) }, drawn.obnd);
			}
			switch (type)
			{
			case TESForm::ftStatic:
			{
				const auto& data = reinterpret_cast<const TESObjectSTAT*>(form)->data;
				drawn.kind = PVB_KIND_STATIC;
				if (data.leafAmplitude != 0 || data.leafFrequency != 0)
				{
					drawn.leaf[0] = data.leafAmplitude;
					drawn.leaf[1] = data.leafFrequency;
				}
				break;
			}
			case TESForm::ftStaticCollection:
				drawn.kind = PVB_KIND_STATIC_COLLECTION;
				drawn.leaf[0] = drawn.leaf[1] = None;
				std::tie(drawn.parts, drawn.part_count) = Keep(PartsOf(reinterpret_cast<const BGSStaticCollection*>(form)));
				break;
			case TESForm::ftFurniture:
				drawn.kind = PVB_KIND_FURNITURE;
				break;
			case TESForm::ftDoor:
				drawn.kind = PVB_KIND_DOOR;
				break;
			default:
				break;
			}
			base.Drawn = drawn;
			return base;
		}

		/// None unless every part has a model
		std::vector<PvbPart> PartsOf(const BGSStaticCollection* collection)
		{
			std::vector<PvbPart> parts;
			if (!collection->dataMap)
				return parts;
			for (const auto& [form, first] : *collection->dataMap)
			{
				const auto made = reinterpret_cast<const TESForm*>(form);
				const auto model = made ? ModelOf(made) : "";
				if (model.empty())
					return {};
				PvbPart part{ .model = Text(model), .remap = None };
				if (const auto swap = SwapModelOf(made))
				{
					part.remap = Remap(swap->GetColorRemapIndex());
					const auto all = SwapOf(swap->GetMaterialSwap());
					part.swap = all.data();
					part.swap_count = all.size();
				}
				std::vector<PvbPlacement> placements;
				for (auto at = static_cast<const Placements*>(first); at; at = at->Next)
					placements.push_back(at->At);
				std::tie(part.placements, part.placement_count) = Keep(placements);
				parts.push_back(part);
			}
			return parts;
		}

		std::optional<PvbRef> ReadRef(const TESObjectREFR* ref)
		{
			const auto& base = BaseOf(ref);
			if (!base.Drawn)
				return std::nullopt;
			auto out = *base.Drawn;
			const auto place = PlacementOf(ref);
			out.form_id = Id(ref);
			std::ranges::copy(place.pos, out.pos);
			std::ranges::copy(place.rot, out.rot);
			out.scale = place.scale;
			out.ref_flags = FlagsOf(ref);

			const auto extras = ExtrasOf(ref);
			const auto fact = [&](bool has, std::uint32_t bit) { out.facts |= has ? bit : 0; };
			fact(Extra(extras, BSExtraData::kEnableStateParent), PVB_FACT_ENABLE_PARENT);
			fact(CanScrap(base, ref->GetPosition()), PVB_FACT_WORKSHOP);
			if (ref->GetFormType() != TESForm::ftReference)
				return out;
			fact(Extra(extras, BSExtraData::kAttachRef), PVB_FACT_ATTACH);
			fact(Extra(extras, BSExtraData::kEmittanceSource), PVB_FACT_EMITTANCE);
			fact(Extra(extras, BSExtraData::kLocationRefType), PVB_FACT_LOCATION_REF_TYPE);
			fact(IsScripted(ref), PVB_FACT_SCRIPTED);
			fact(out.kind == PVB_KIND_DOOR && Extra(extras, BSExtraData::kTeleport), PVB_FACT_LOAD_DOOR);
			std::vector<std::uint32_t> linked;
			for (const auto& link : LinksOf(ref))
				linked.push_back(link.Keyword ? Id(link.Keyword) : 0);
			std::tie(out.linked, out.linked_count) = Keep(linked);
			if (const auto swap = ExtraForm<BGSMaterialSwap>(extras, BSExtraData::kMaterialSwap))
			{
				const auto all = SwapOf(swap);
				out.swap = all.data();
				out.swap_count = all.size();
			}
			if (const auto room = ExtraForm<TESForm>(extras, BSExtraData::kMultiboundRef))
				out.room = Id(room);
			return out;
		}

		Snapshot& _out;
		const LoadOrder& _order;
		/// Null to leave the ids as they are
		const FileIds* _ids;
		const TESDataHandler& _data;
		std::unordered_set<const TESForm*> _made;
		const TESForm* _benchKeyword = nullptr;
		std::vector<Bench> _benches;
		std::unordered_map<const TESForm*, Base> _bases;
		std::unordered_map<const BGSMaterialSwap*, std::span<const PvbSubstitution>> _swaps;
	};

	namespace
	{
		// apart, as a function with __try cannot have objects to destroy
		bool ReadInto(Snapshot& out, const TESObjectCELL& interior, const LoadOrder& order, const FileIds* ids)
		{
			try
			{
				Reader(out, order, ids).Read(interior);
				return true;
			}
			catch (const std::exception& e)
			{
				_ERROR("[pvb] could not read a cell: %s", e.what());
				return false;
			}
		}
	}

	bool Snapshot::Read(const TESObjectCELL& interior, const LoadOrder& order, const FileIds* ids) noexcept
	{
		__try
		{
			return ReadInto(*this, interior, order, ids);
		}
		__except (EXCEPTION_EXECUTE_HANDLER)
		{
			_ERROR("[pvb] exception %08X while reading a cell", GetExceptionCode());
			return false;
		}
	}
}
