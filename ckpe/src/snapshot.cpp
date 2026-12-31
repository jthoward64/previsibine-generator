// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "snapshot.h"

#include "guard.h"
#include "plugin_file.h"

#include <windows.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <limits>
#include <map>
#include <optional>
#include <ranges>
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
#include <EditorAPI/T/TESRegion.h>
#include <EditorAPI/T/TESWorldSpace.h>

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
		// of TESRegionList, where the CK's writer of XCLR starts. CKPE's TESRegion fits as well: the CK loads RPLI to 0x38 and ANAM
		// to 0x60, and saves WNAM from 0x40
		constexpr std::size_t RegionItems = 0x08;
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
		constexpr float CellSize = 4096;
		// fAccurateOcclusionThreshold
		constexpr float LeastThreshold = 768;
		constexpr std::size_t LandPoints = 33 * 33;
		// of WRLD: DATA and PNAM
		constexpr std::uint8_t NoLandscape = 0x10;
		constexpr std::uint16_t UseLandData = 0x1;
	}

	/// Fills a snapshot
	class Reader
	{
	public:
		Reader(Snapshot& out, const LoadOrder& order, const FileIds* ids) :
			_out(out), _order(order), _ids(ids), _data(*Common::Relocation<const TESDataHandler*>(IDs::TESDataHandler::Instance).Get())
		{
		}

		void Read(const Selection& selection)
		{
			ReadRecipes();
			const auto& chosen = selection.All();
			auto& cells = _out._cells;
			cells.assign(chosen.size(), {});
			std::vector<std::vector<const TESObjectREFR*>> placed;
			for (const auto& [at, precombine, previs] : chosen)
				placed.push_back(PlacedIn(at));
			for (const auto& refs : placed)
				for (const auto ref : refs)
				{
					BaseOf(ref);
					SwapOn(ref);
				}
			for (std::size_t i = 0; i < cells.size(); i++)
				if (const auto world = chosen[i].Cell.In)
					ChooseLand(chosen[i].Cell, *world);
			for (const auto& at : chosen)
				if (PhysicsOf(*at.Cell.Form).empty())
					_earlier.try_emplace(at.Cell.Form->GetFormID());
			ReadFiles();

			for (std::size_t i = 0; i < cells.size(); i++)
			{
				const auto& [at, precombine, previs] = chosen[i];
				auto& cell = cells[i];
				cell.form_id = Id(at.Form);
				cell.plugin = OwnerOf(at.Form);
				cell.precombine = precombine;
				cell.previs = previs;
				cell.threshold = ThresholdOf(at);
				if (at.In)
					ReadExterior(at, cell);
				else
					ReadMarkers(placed[i], cell);
				ReadLists(*at.Form, placed[i], cell);

				const auto& benches = at.In ? BenchesOf(*at.In) : BenchesIn(placed[i]);
				std::vector<PvbRef> refs;
				for (const auto ref : placed[i])
					if (const auto read = ReadRef(ref, benches))
						refs.push_back(*read);
				std::tie(cell.refs, cell.ref_count) = Keep(refs);
			}
		}

	private:
		struct Base
		{
			/// Null for one that draws nothing, as it has no model
			std::optional<PvbRef> Drawn;
			bool Made, Room, Portal;
			/// Of a collection, with the form id of each
			std::span<PvbPart> Parts = {};
			std::vector<std::uint32_t> PartForms = {};
		};

		/// What is read of a LAND record
		struct Land
		{
			float Offset;
			/// Null if it has no heights
			const std::int8_t* Deltas;
		};

		struct WorldData
		{
			std::map<Grid, std::vector<const TESObjectREFR*>> Persistent;
			std::optional<std::vector<Bench>> Benches;
		};

		static bool IsPlaced(const TESObjectREFR* ref) { return ref && ref->GetParent() && !(FlagsOf(ref) & Temporary); }

		static auto ItemsOf(const TESObjectCELL& cell)
		{
			return std::span(cell.GetItemsConst(), cell.GetItemCount()) | std::views::filter(&IsPlaced);
		}

		/// Persistent references are in a cell of their own, wherever they stand
		static const TESObjectCELL* PersistentCell(const TESWorldSpace& world) { return static_cast<const TESObjectCELL*>(world.persistentCell); }

		WorldData& DataOf(const TESWorldSpace& world)
		{
			const auto [at, added] = _worlds.try_emplace(&world);
			if (const auto cell = PersistentCell(world); added && cell)
				for (const auto ref : ItemsOf(*cell))
				{
					const auto pos = ref->GetPosition();
					at->second.Persistent[{ static_cast<int>(std::floor(pos.x / CellSize)), static_cast<int>(std::floor(pos.y / CellSize)) }].push_back(ref);
				}
			return at->second;
		}

		std::vector<const TESObjectREFR*> PlacedIn(const Cells::Place& at)
		{
			std::vector<const TESObjectREFR*> placed;
			std::ranges::copy(ItemsOf(*at.Form), std::back_inserter(placed));
			if (at.In)
			{
				// a cell that was opened has some of them too
				const std::unordered_set<const TESObjectREFR*> own(placed.begin(), placed.end());
				auto& persistent = DataOf(*at.In).Persistent;
				if (const auto more = persistent.find(at.At); more != persistent.end())
					std::ranges::copy_if(more->second, std::back_inserter(placed), [&](const auto ref) { return !own.contains(ref); });
			}
			return placed;
		}

		PvbStr OwnerOf(const TESForm* form)
		{
			const auto plugin = _order.OwnerOf(form->GetFormID());
			return plugin ? Text(plugin->Name) : PvbStr{};
		}

		/// Its own terrain, then that of the worldspaces it takes its land from
		void ChooseLand(const Cells::Place& at, const TESWorldSpace& world)
		{
			auto& lands = _landOf[at.Form];
			if (world.flags & NoLandscape)
				return;
			const auto add = [&](const TESObjectCELL* cell)
			{
				if (const auto land = cell ? cell->GetLandspaceConst() : nullptr)
				{
					lands.push_back(land->GetFormID());
					_lands.try_emplace(land->GetFormID());
				}
			};
			add(at.Form);
			std::unordered_set<const TESWorldSpace*> seen{ &world };
			for (auto from = &world; from->parentUseFlags & UseLandData && from->parentWorld && seen.insert(from->parentWorld).second;)
			{
				from = from->parentWorld;
				const auto key = static_cast<std::int32_t>(static_cast<std::uint32_t>(at.At.first) << 16 | static_cast<std::uint16_t>(at.At.second));
				for (const auto& [grid, cell] : from->cellMap)
					if (grid == key)
						add(cell);
			}
		}

		void ReadExterior(const Cells::Place& at, PvbCell& cell)
		{
			cell.exterior = true;
			cell.worldspace_id = Id(at.In);
			cell.worldspace_plugin = OwnerOf(at.In);
			std::tie(cell.grid_x, cell.grid_y) = at.At;
			cell.default_land = at.In->defaultLandHeight;
			const auto own = at.Form->GetLandspaceConst();
			// the CK makes land for a cell it opens, which no plugin has
			for (const auto form : _landOf[at.Form])
				if (const auto& land = _lands[form]; land)
				{
					if (land->Deltas)
					{
						cell.land_deltas = land->Deltas;
						cell.land_offset = land->Offset;
						cell.land_id = own && own->GetFormID() == form ? Id(form) : cell.form_id;
					}
					return;
				}
		}

		template <class T>
		std::pair<T*, std::size_t> Keep(const std::vector<T>& items)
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

		static std::string Lower(std::string_view text)
		{
			std::string out(text);
			std::ranges::transform(out, out.begin(), [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
			return out;
		}

		/// Those without a rank go last
		template <class T, class Key, class F>
		static void SortBy(std::span<T> items, const std::unordered_map<Key, std::size_t>& ranks, F&& key)
		{
			std::vector<std::pair<std::size_t, T>> ranked;
			for (std::size_t i = 0; i < items.size(); i++)
			{
				const auto rank = ranks.find(key(i));
				ranked.emplace_back(rank == ranks.end() ? ranks.size() : rank->second, items[i]);
			}
			std::ranges::stable_sort(ranked, {}, &std::pair<std::size_t, T>::first);
			std::ranges::copy(ranked | std::views::values, items.begin());
		}

		/// What the CK does not hold as saved: the bounds of bases, which it replaces with the model's of the last reference that
		/// loaded, the order of the parts of collections and of the entries of material swaps, and the terrain, whose heights it
		/// has only for the cells that are open. Also the XPRI of cells that are without in their last plugin, as that of an earlier
		/// one is then in force
		void ReadFiles()
		{
			std::map<std::string_view, std::unordered_map<std::uint32_t, Base*>> wanted;
			const auto types = reinterpret_cast<std::uintptr_t>(GetModuleHandleA(nullptr)) + FormTypes;
			for (auto& [form, base] : _bases)
				if (base.Drawn)
					wanted[*reinterpret_cast<const char* const*>(types + 24 * form->GetFormType())][form->GetFormID()] = &base;

			std::unordered_map<std::uint32_t, std::span<PvbSubstitution>> swaps;
			for (const auto& [form, swap] : _swaps)
				if (form)
					swaps.emplace(reinterpret_cast<const TESForm*>(form)->GetFormID(), swap);
			// by the last plugin that has the form
			std::unordered_map<Base*, std::unordered_map<std::uint32_t, std::size_t>> parts;
			std::unordered_map<std::uint32_t, std::unordered_map<std::string, std::size_t>> entries;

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
							if (base->second->Parts.empty())
								return;
							auto& ranks = parts[base->second];
							ranks.clear();
							record.ForEachField([&](std::string_view kind, Bytes field)
							{
								if (kind == "ONAM")
									if (const auto part = ids.ToLoadOrder(pvb::Read<std::uint32_t>(field, 0)))
										ranks.try_emplace(*part, ranks.size());
								return true;
							});
						});
					if (!swaps.empty())
						file.ForEach("MSWP", [&](const PluginFile::Record& record)
						{
							const auto form = ids.ToLoadOrder(record.Form);
							if (!form || !swaps.contains(*form))
								return;
							auto& ranks = entries[*form];
							ranks.clear();
							record.ForEachField([&](std::string_view kind, Bytes field)
							{
								if (kind == "BNAM")
								{
									const auto name = pvb::Text(field, 0, field.size());
									ranks.try_emplace(Lower(name.substr(0, name.find('\0'))), ranks.size());
								}
								return true;
							});
						});
					for (const auto type : { "CELL", "WRLD" })
						if (!_earlier.empty())
							file.ForEach(type, [&](const PluginFile::Record& record)
							{
								const auto form = record.Type == "CELL" ? ids.ToLoadOrder(record.Form) : std::nullopt;
								const auto cell = form ? _earlier.find(*form) : _earlier.end();
								if (cell == _earlier.end())
									return;
								const auto field = record.Field("XPRI");
								if (field.empty())
									return;
								cell->second.clear();
								for (std::size_t i = 0; i < field.size(); i += sizeof(std::uint32_t))
									if (const auto listed = pvb::Read<std::uint32_t>(field, i))
										if (const auto id = ids.ToLoadOrder(listed))
											cell->second.push_back(*id);
							});
					if (!_lands.empty())
						file.ForEach("WRLD", [&](const PluginFile::Record& record)
						{
							const auto form = record.Type == "LAND" ? ids.ToLoadOrder(record.Form) : std::nullopt;
							const auto land = form ? _lands.find(*form) : _lands.end();
							if (land == _lands.end())
								return;
							land->second = Land{};
							if (const auto field = record.Field("VHGT"); !field.empty())
							{
								const auto deltas = Part(field, sizeof(float), LandPoints);
								const auto from = reinterpret_cast<const std::int8_t*>(deltas.data());
								land->second = Land{ pvb::Read<float>(field, 0), Keep(std::vector(from, from + LandPoints)).first };
							}
						});
				}
				catch (const std::exception& e)
				{
					throw std::runtime_error(loaded.Name + ": " + e.what());
				}
			}
			for (const auto& [base, ranks] : parts)
				SortBy(base->Parts, ranks, [&](std::size_t i) { return base->PartForms[i]; });
			for (const auto& [form, ranks] : entries)
			{
				const auto swap = swaps[form];
				SortBy(swap, ranks, [&](std::size_t i) { return Lower({ reinterpret_cast<const char*>(swap[i].from.ptr), swap[i].from.len }); });
			}
		}

		const TESForm* DefaultObject(std::string_view name) const
		{
			for (const auto form : _data.arrDFOB)
				if (const auto id = form->GetFormEditorID(); id && name == id)
					return reinterpret_cast<const BGSDefaultObject*>(form)->form;
			return nullptr;
		}

		void ReadRecipes()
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
			_areaKeyword = DefaultObject("WorkshopLinkedPrimitiveKeyword");
		}

		bool IsBench(const TESForm* base)
		{
			const auto [at, added] = _isBench.try_emplace(base);
			if (added)
				if (const auto keywords = Cast<BGSKeywordForm>(base, "class BGSKeywordForm"); keywords && _benchKeyword)
					at->second = std::ranges::contains(std::span(keywords->GetKeywords(), keywords->GetKeywordCount()), _benchKeyword, [](const void* k) { return static_cast<const TESForm*>(k); });
			return at->second;
		}

		std::vector<Bench> BenchesIn(const std::vector<const TESObjectREFR*>& placed)
		{
			std::unordered_map<const TESForm*, std::vector<Area>> areas;
			for (const auto ref : placed)
				if (const auto primitive = PrimitiveOf(ref); primitive && _areaKeyword)
					for (const auto& link : LinksOf(ref))
						if (link.Keyword == _areaKeyword)
							areas[link.Ref].emplace_back(ref, primitive);
			std::vector<Bench> benches;
			for (const auto ref : placed)
				if (IsBench(ref->GetParent()))
					benches.push_back({ ref->GetPosition(), areas[ref] });
			return benches;
		}

		/// A bench reaches into cells around its own
		const std::vector<Bench>& BenchesOf(const TESWorldSpace& world)
		{
			auto& benches = DataOf(world).Benches;
			if (!benches)
			{
				std::vector<const TESObjectREFR*> placed;
				const auto add = [&](const TESObjectCELL* cell)
				{
					if (cell)
						for (const auto ref : ItemsOf(*cell))
							if (PrimitiveOf(ref) || IsBench(ref->GetParent()))
								placed.push_back(ref);
				};
				add(PersistentCell(world));
				for (const auto& [_, cell] : world.cellMap)
					add(cell);
				benches = BenchesIn(placed);
			}
			return *benches;
		}

		static bool CanScrap(const Base& base, NiAPI::NiPoint3 at, const std::vector<Bench>& benches)
		{
			const double x = at.x, y = at.y, z = at.z + 3.0;
			return base.Made && std::ranges::any_of(benches, [&](const Bench& bench)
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

		void ReadMarkers(const std::vector<const TESObjectREFR*>& placed, PvbCell& cell)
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
			std::tie(cell.markers, cell.marker_count) = Keep(markers);
		}

		/// The highest occlusion accuracy distance of the cell's regions, 0 if they cannot be read. The CK gives a region the world of
		/// the first cell that lists it, not that of its record
		static float ThresholdOf(const Cells::Place& at)
		{
			float highest = LeastThreshold;
			const auto read = Guarded("reading the regions of a cell", [&]
			{
				const auto list = ExtraForm<void>(At<const void*>(at.Form, CellExtraData), BSExtraData::kRegionList);
				if (!list)
					return;
				for (auto item = At<BSSimpleList<TESRegion>>(list, RegionItems).Begin(); !item.End(); ++item)
				{
					const auto region = *item;
					if (!region || FlagsOf(region) & Deleted || (region->worldSpace && region->worldSpace != at.In))
						continue;
					const bool area = region->pointLists && region->pointLists->Count();
					if (area && std::isfinite(region->occlusionAccuracy))
						highest = std::max(highest, region->occlusionAccuracy);
				}
			});
			return read ? highest : 0;
		}

		/// As the CK has them, which is as the last plugin with the cell does
		static const BSTSet<std::uint32_t>& PhysicsOf(const TESObjectCELL& cell)
		{
			static const BSTSet<std::uint32_t> none;
			const auto previs = Extra(At<const void*>(&cell, CellExtraData), BSExtraData::kCellPrevisRefs);
			return previs ? At<BSTSet<std::uint32_t>>(previs, ExtraPayload) : none;
		}

		/// XPRI and XCRI
		void ReadLists(const TESObjectCELL& from, const std::vector<const TESObjectREFR*>& placed, PvbCell& cell)
		{
			const auto extras = At<const void*>(&from, CellExtraData);
			const auto files = from.GetModInfo();
			const auto combined = Extra(extras, BSExtraData::kCellCombinedRefs);
			std::unordered_set<std::uint32_t> here;
			for (const auto ref : placed)
				here.insert(ref->GetFormID());
			std::vector<std::uint32_t> physics;
			if (const auto earlier = _earlier.find(from.GetFormID()); earlier != _earlier.end())
			{
				if (combined)
					for (const auto& [id, _] : At<BSTHashMap<std::uint32_t, std::uint32_t>>(combined, ExtraPayload))
						here.erase(id);
				for (const auto id : earlier->second)
					if (here.contains(id))
						physics.push_back(Id(id));
			}
			else if (files && files->size)
			{
				// the CK leaves the ids as the last plugin with the cell has them
				const auto last = _order.Find(files->entries[files->size - 1]);
				if (!last)
					throw std::runtime_error("the cell's last plugin is not loaded");
				auto ids = _idsOf.find(last);
				if (ids == _idsOf.end())
					ids = _idsOf.emplace(last, FileIds(_order, *last, PluginFile(CkFolder() / "Data" / last->Name).Masters())).first;
				for (const auto id : PhysicsOf(from))
					if (const auto form = ids->second.ToLoadOrder(id); form && here.contains(*form))
						physics.push_back(Id(*form));
			}
			std::ranges::sort(physics);
			std::tie(cell.physics, cell.physics_count) = Keep(physics);
			if (combined)
			{
				const auto& keys = At<BSTArray<std::uint32_t>>(combined, ExtraPayload + sizeof(BSTHashMap<std::uint32_t, std::uint32_t>));
				std::tie(cell.combined, cell.combined_count) = Keep(std::vector(keys.data(), keys.data() + keys.size()));
			}
		}

		/// That of a reference comes before that of its base
		std::span<const PvbSubstitution> SwapOn(const TESObjectREFR* ref) { return SwapOf(ExtraForm<BGSMaterialSwap>(ExtrasOf(ref), BSExtraData::kMaterialSwap)); }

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
			const auto type = form->GetFormType();
			if (const auto name = type == TESForm::ftStatic ? form->GetFormEditorID() : nullptr)
			{
				base.Room = !strcmp(name, "RoomMarker");
				base.Portal = !strcmp(name, "PortalMarker");
			}

			const auto model = ModelOf(form);
			if (model.empty())
				return base;
			PvbRef drawn{ .kind = PVB_KIND_OTHER, .model = Text(model), .remap = None, .alpha_cutoff = -1, .leaf = { 1, 1 }, .obnd = { None, None, None, None, None, None }, .base_flags = FlagsOf(form) };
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
				ReadParts(reinterpret_cast<const BGSStaticCollection*>(form), base);
				drawn.parts = base.Parts.data();
				drawn.part_count = base.Parts.size();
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
		void ReadParts(const BGSStaticCollection* collection, Base& base)
		{
			std::vector<PvbPart> parts;
			std::vector<std::uint32_t> forms;
			if (!collection->dataMap)
				return;
			for (const auto& [form, first] : *collection->dataMap)
			{
				const auto made = reinterpret_cast<const TESForm*>(form);
				const auto model = made ? ModelOf(made) : "";
				if (model.empty())
					return;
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
				// the CK puts each before those it has read
				std::ranges::reverse(placements);
				std::tie(part.placements, part.placement_count) = Keep(placements);
				parts.push_back(part);
				forms.push_back(made->GetFormID());
			}
			const auto [items, count] = Keep(parts);
			base.Parts = { items, count };
			base.PartForms = std::move(forms);
		}

		std::optional<PvbRef> ReadRef(const TESObjectREFR* ref, const std::vector<Bench>& benches)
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
			fact(CanScrap(base, ref->GetPosition(), benches), PVB_FACT_WORKSHOP);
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
			if (ExtraForm<BGSMaterialSwap>(extras, BSExtraData::kMaterialSwap))
			{
				const auto all = SwapOn(ref);
				out.swap = all.data();
				out.swap_count = all.size();
			}
			if (const auto room = ExtraForm<TESForm>(extras, BSExtraData::kMultiboundRef))
				out.room = Id(room);
			if (const auto alpha = Extra(extras, BSExtraData::kAlphaCutoff))
				out.alpha_cutoff = At<std::uint8_t>(alpha, ExtraPayload);
			return out;
		}

		Snapshot& _out;
		const LoadOrder& _order;
		/// Null to leave the ids as they are
		const FileIds* _ids;
		const TESDataHandler& _data;
		std::unordered_set<const TESForm*> _made;
		const TESForm* _benchKeyword = nullptr;
		const TESForm* _areaKeyword = nullptr;
		std::unordered_map<const TESForm*, bool> _isBench;
		std::unordered_map<const TESWorldSpace*, WorldData> _worlds;
		/// Form ids of LAND, the first that a plugin has counts
		std::unordered_map<const TESObjectCELL*, std::vector<std::uint32_t>> _landOf;
		std::unordered_map<std::uint32_t, std::optional<Land>> _lands;
		std::unordered_map<const LoadOrder::Plugin*, FileIds> _idsOf;
		/// XPRI, by cell
		std::unordered_map<std::uint32_t, std::vector<std::uint32_t>> _earlier;
		std::unordered_map<const TESForm*, Base> _bases;
		std::unordered_map<const BGSMaterialSwap*, std::span<PvbSubstitution>> _swaps;
	};

	bool Snapshot::Read(const Selection& selection, const LoadOrder& order, const FileIds* ids) noexcept
	{
		return Guarded("reading the cells", [&] { Reader(*this, order, ids).Read(selection); });
	}
}
