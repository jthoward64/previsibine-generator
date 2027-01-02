// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "build.h"

#include <windows.h>

#include <chrono>
#include <algorithm>
#include <format>
#include <fstream>
#include <map>
#include <set>
#include <unordered_map>

#include "active_plugin.h"
#include "first_failure.h"
#include "game_files.h"
#include "index.h"
#include "mapped_file.h"
#include "past.h"
#include "write_back.h"

#include <CKPE.Common.LogWindow.h>

namespace pvb
{
	namespace
	{
		constexpr auto StagingFolder = L"pvb-staging";

		/// The generator, loaded at the first build
		struct Library
		{
			decltype(&pvb_run) Run;
			decltype(&pvb_setting) Setting;
			decltype(&pvb_validate_settings) ValidateSettings;
			decltype(&pvb_result_output) Output;
			decltype(&pvb_result_free) FreeResult;
			decltype(&pvb_error_message) Message;
			decltype(&pvb_error_free) FreeError;

			static const Library& Get()
			{
				static const Library library;
				return library;
			}

			/// The message of an error, which it frees
			std::string Reason(PvbError* error) const
			{
				const std::unique_ptr<PvbError, decltype(FreeError)> why(error, FreeError);
				const auto text = Message(error);
				return std::string(reinterpret_cast<const char*>(text.ptr), text.len);
			}

		private:
			Library()
			{
				const auto path = CkFolder() / "pvb.dll";
				const auto module = LoadLibraryW(path.c_str());
				if (!module)
					throw std::runtime_error(std::format("pvb.dll could not be loaded from the Creation Kit's folder, error {}", GetLastError()));
				const auto find = [&](auto& to, const char* name)
				{
					to = reinterpret_cast<std::remove_reference_t<decltype(to)>>(GetProcAddress(module, name));
					if (!to)
						throw std::runtime_error(std::format("pvb.dll has no {}", name));
				};
				decltype(&pvb_interface) number;
				find(number, "pvb_interface");
				if (number() != PVB_INTERFACE)
					throw std::runtime_error("pvb.dll is of another version than this plugin: unpack all files of one release of pvb-ckpe");
				find(Run, "pvb_run");
				find(Setting, "pvb_setting");
				find(ValidateSettings, "pvb_validate_settings");
				find(Output, "pvb_result_output");
				find(FreeResult, "pvb_result_free");
				find(Message, "pvb_error_message");
				find(FreeError, "pvb_error_free");
			}
		};

		std::filesystem::path ReplacedFolder()
		{
			return CkFolder() / StagingFolder / "replaced";
		}

		/// Moves a file over another one, even if that is open but shared for deletion
		std::error_code MoveOver(const std::filesystem::path& file, const std::filesystem::path& to)
		{
			std::error_code error;
			std::filesystem::rename(file, to, error);
			if (!error)
				return {};
			static unsigned count = 0;
			std::filesystem::create_directories(ReplacedFolder());
			const auto aside = ReplacedFolder() / std::format("{}-{}", GetTickCount64(), count++);
			if (std::error_code open; std::filesystem::rename(to, aside, open), open)
				return error;
			std::filesystem::rename(file, to, error);
			if (std::error_code ignored; error)
				std::filesystem::rename(aside, to, ignored);
			return error;
		}

		/// Those still open go when the CK ends, or else with the next build
		void DropReplaced()
		{
			std::error_code ignored;
			for (const auto& file : std::filesystem::directory_iterator(ReplacedFolder(), ignored))
				std::filesystem::remove(file.path(), ignored);
		}

		PvbStr Str(std::string_view text) { return { reinterpret_cast<const std::uint8_t*>(text.data()), text.size() }; }

		/// They borrow the settings
		std::vector<PvbSettingValue> ValuesOf(const Settings& settings)
		{
			const auto& library = Library::Get();
			std::vector<PvbSettingValue> out;
			for (const auto& [name, value] : settings)
			{
				const auto setting = library.Setting(Str(name));
				if (!setting)
					throw std::runtime_error(std::format("no option {}", name));
				PvbValue text{ PVB_VALUE_TEXT };
				text.of.text = Str(value);
				out.push_back({ setting, text });
			}
			return out;
		}

		/// None without the file. Throws std::runtime_error, with the reason for the user, if the generator would not take them
		Settings ReadSettings()
		{
			constexpr auto Name = "pvb.json";
			const auto file = MappedFile::Open(CkFolder() / Name);
			if (!file)
				return {};
			try
			{
				const auto data = file->Data();
				auto settings = ParseSettings({ reinterpret_cast<const char*>(data.data()), data.size() });
				const auto values = ValuesOf(settings);
				const auto& library = Library::Get();
				if (PvbError* error = nullptr; !library.ValidateSettings(values.data(), values.size(), &error))
					throw std::runtime_error(library.Reason(error));
				for (const auto& [name, value] : settings)
					CKPE::_CONSOLE("[pvb] %s: %s = %s", Name, name.c_str(), value.c_str());
				return settings;
			}
			catch (const std::exception& e)
			{
				throw std::runtime_error(std::format("{} beside CreationKit.exe: {}", Name, e.what()));
			}
		}
	}

	Build::Build(HWND main, std::vector<std::uint32_t> forms, Parts what) :
		_settings(ReadSettings()), _plugin(SaveActive(main)), _ids(_order, *_order.Active(), _order.MastersOnSave()), _forms(std::move(forms)), _what(what)
	{
		Library::Get();
		const PluginFile saved(CkFolder() / "Data" / _plugin);
		if (saved.Masters() != _order.MastersOnSave())
			throw std::runtime_error(std::format("{} was saved with other masters than the plugins that are loaded.", _plugin));
		if (_what.Meshes)
			_beside = BuiltBefore(saved);
		if (!_snapshot.Read(Selection(Cells(), _order, _forms, _what, _beside), _order, &_ids))
			throw std::runtime_error("The cells could not be read. The log has the reason.");
		if (std::ranges::none_of(_snapshot.Cells(), [](const PvbCell& cell) { return cell.precombine || cell.previs; }))
			throw std::runtime_error("There is nothing to build. Cells are left out that are deleted, that belong to a light plugin, as the game finds no files for those, or that are marked No Previs when only previs is built.");
		for (const auto& cell : _snapshot.Cells())
			if (cell.precombine || cell.previs)
				_built.emplace(cell.form_id, cell.previs);
		for (const auto type : { "CELL", "WRLD" })
			saved.ForEach(type, [&](const PluginFile::Record& record)
			{
				if (record.Type == "CELL" || record.Type == "WRLD")
					_places.insert(record.Form);
			});

		_folder = CkFolder() / StagingFolder / _plugin;
		_thread = std::jthread([this] { Run(); });
	}

	Build::~Build()
	{
		Cancel();
	}

	void Build::Run() noexcept
	{
		try
		{
			Make();
		}
		catch (const std::exception& e)
		{
			_failure = e.what();
			// the files of a run fit only each other
			std::error_code ignored;
			std::filesystem::remove_all(_folder, ignored);
		}
		_ended = true;
	}

	void Build::Write(const PvbFile& file)
	{
		const auto path = _folder / PathOf(file.path);
		std::filesystem::create_directories(path.parent_path());
		std::ofstream to(path, std::ios::binary);
		to.write(reinterpret_cast<const char*>(file.data), static_cast<std::streamsize>(file.len));
		to.close();
		if (!to)
			throw std::runtime_error(std::format("{} could not be written", path.string()));
		_files++;
	}

	void Build::Make()
	{
		const auto start = std::chrono::steady_clock::now();
		const auto& library = Library::Get();
		std::filesystem::remove_all(_folder);
		std::filesystem::create_directories(_folder);
		GameFiles files(_order);
		const auto assets = files.Assets();

		struct Context
		{
			Build& Of;
			FirstFailure Failure;
		} context{ *this, {} };
		const PvbSink sink{
			.size = sizeof(PvbSink),
			.ctx = &context,
			.write = [](void* ctx, PvbFile file)
			{
				auto& c = *static_cast<Context*>(ctx);
				return c.Failure.Try([&]
				{
					if (c.Of._cancelled)
						return false;
					c.Of.Write(file);
					return true;
				});
			},
			.written = {
				.ctx = &context,
				.read = [](void* ctx, PvbStr path, PvbBytes* out)
				{
					auto& c = *static_cast<Context*>(ctx);
					return c.Failure.Try([&] { return Lend(c.Of._folder / PathOf(path), *out); });
				},
				.release = &Release,
			},
		};
		const auto cells = _snapshot.Cells();
		// lent from the Data folder until the run ends
		const auto state = Past(_plugin).State();
		const auto before = state ? state->Data() : Bytes();
		const PvbPrevious previous{
			.size = sizeof(PvbPrevious),
			.state = reinterpret_cast<const std::uint8_t*>(before.data()),
			.state_len = before.size(),
			.output = {
				.ctx = &context,
				.read = [](void* ctx, PvbStr path, PvbBytes* out)
				{
					return static_cast<Context*>(ctx)->Failure.Try([&] { return Lend(CkFolder() / "Data" / PathOf(path), *out); });
				},
				.release = &Release,
			},
		};
		const PvbPatch patch{ .size = sizeof(PvbPatch), .plugin = Str(_plugin), .cells = cells.data(), .cell_count = cells.size(), .files = &sink, .previous = &previous };
		const PvbPatch* const patches[] = { &patch };

		PvbResult* made = nullptr;
		PvbError* error = nullptr;
		const auto values = ValuesOf(_settings);
		std::vector<PvbStr> plugins;
		for (const auto& plugin : _order.Plugins())
			plugins.push_back(Str(plugin.Name));
		const PvbHost host{
			.size = sizeof(PvbHost),
			.ctx = this,
			.go_on = [](void* ctx) { return !static_cast<const Build*>(ctx)->_cancelled; },
			.plugins = plugins.data(),
			.plugin_count = plugins.size(),
		};
		const auto done = library.Run(patches, 1, &assets, values.data(), values.size(), &host, &made, &error);
		_result = std::shared_ptr<PvbResult>(made, library.FreeResult);
		const auto why = done ? std::string() : library.Reason(error);
		if (!done && _cancelled)
			throw std::runtime_error("cancelled");
		if (const auto failure = context.Failure.Reason(); !failure.empty())
			throw std::runtime_error(failure);
		// a file that cannot be read is to the generator as one that is not there
		if (const auto failure = files.Failure(); !failure.empty())
			throw std::runtime_error(failure);
		if (!done)
			throw std::runtime_error(why);

		if (!_what.Meshes)
			KeepIndex();
		_seconds = std::chrono::duration<double>(std::chrono::steady_clock::now() - start).count();
	}

	std::span<const PvbCellOut> Build::Made() const
	{
		const auto& output = *Library::Get().Output(_result.get(), 0);
		return { output.cells, output.cell_count };
	}

	void Build::KeepIndex() const
	{
		const auto name = std::filesystem::path(_plugin).replace_extension(".cdx");
		const auto earlier = MappedFile::Open(CkFolder() / "Data" / name);
		if (!earlier)
			return;
		std::vector<std::byte> all;
		try
		{
			// closed before it is written
			all = MergeIndex(MappedFile::Open(_folder / name)->Data(), earlier->Data(), _places);
		}
		catch (const std::exception& e)
		{
			throw std::runtime_error(std::format("{} cannot be added to: {}", name.string(), e.what()));
		}
		std::ofstream to(_folder / name, std::ios::binary);
		to.write(reinterpret_cast<const char*>(all.data()), static_cast<std::streamsize>(all.size()));
		to.close();
		if (!to)
			throw std::runtime_error(std::format("{} could not be written", name.string()));
	}

	std::vector<std::uint32_t> Build::BuiltBefore(const PluginFile& plugin) const
	{
		const auto data = CkFolder() / "Data";
		std::vector<std::uint32_t> out;
		const auto look = [&](const PluginFile::Record& record)
		{
			const auto form = record.Type == "CELL" ? _ids.ToLoadOrder(record.Form) : std::nullopt;
			if (!form)
				return;
			// what a cell has from another plugin is in archives
			const auto meshes = record.Field("XCRI");
			bool has = false;
			for (std::size_t i = 0, count = meshes.empty() ? 0 : pvb::Read<std::uint32_t>(meshes, 0); i < count && !has; i++)
				has = std::filesystem::exists(data / "Meshes" / "PreCombined" / std::format("{:08x}_{:08x}_oc.nif", record.Form & 0xFFFFFF, pvb::Read<std::uint32_t>(meshes, 8 + 4 * i)));
			const auto centre = record.Field("RVIS");
			const auto tome = centre.empty() ? record.Form : pvb::Read<std::uint32_t>(centre, 0);
			if (has || (!record.Field("VISI").empty() && std::filesystem::exists(data / "Vis" / _order.OwnerOf(*form)->Name / std::format("{:08x}.uvd", tome & 0xFFFFFF))))
				out.push_back(*form);
		};
		plugin.ForEach("CELL", look);
		plugin.ForEach("WRLD", look);
		return out;
	}

	void Build::CheckSaved(std::uint16_t date) const
	{
		struct Wanted
		{
			const PvbCellOut& Made;
			std::set<std::pair<std::uint32_t, std::uint32_t>> Pairs;
			bool Found;
		};
		std::map<std::uint32_t, Wanted> cells;
		// a reference is combined in one cell
		std::unordered_map<std::uint32_t, std::uint32_t> combined;
		for (const auto& made : Made())
		{
			auto& pairs = cells.emplace(made.form_id, Wanted{ made, {}, false }).first->second.Pairs;
			for (const auto& mesh : std::span(made.meshes, made.mesh_count))
				for (const auto ref : std::span(mesh.refs, mesh.ref_count))
				{
					pairs.emplace(ref, mesh.key);
					combined.emplace(ref, made.form_id);
				}
		}

		const PluginFile saved(CkFolder() / "Data" / _plugin);
		const auto fail = [&](std::string_view what) { throw std::runtime_error(std::format("{} was saved, but {}.", _plugin, what)); };
		if (saved.Masters() != _order.MastersOnSave())
			fail("with other masters than before");
		const auto check = [&](const PluginFile::Record& record)
		{
			if (const auto in = combined.find(record.Form); in != combined.end() && (record.Form >> 24) == (in->second >> 24) && (record.Date == 0 || record.Date > date))
				fail(std::format("the reference {:08X} is not dated, so the game would not use the combined meshes", record.Form));
			const auto at = record.Type == "CELL" ? cells.find(record.Form) : cells.end();
			if (at == cells.end())
				return;
			auto& [made, pairs, found] = at->second;
			found = true;
			const auto wrong = [&](std::string_view field) { fail(std::format("the cell {:08X} has not the {} of the build", record.Form, field)); };
			const auto words = [&](std::string_view field)
			{
				const auto data = record.Field(field);
				std::vector<std::uint32_t> out(data.size() / 4);
				std::memcpy(out.data(), data.data(), out.size() * 4);
				return out;
			};
			const auto dated = [&](std::string_view field)
			{
				const auto data = record.Field(field);
				return data.size() == sizeof(date) && pvb::Read<std::uint16_t>(data, 0) == date;
			};

			if (made.has_physics ? !dated("VISI") : !record.Field("VISI").empty())
				wrong("VISI");
			if (words("RVIS") != (made.has_tome_of ? std::vector{ made.in_tome_of } : std::vector<std::uint32_t>()))
				wrong("RVIS");
			std::set physics(made.physics, made.physics + made.physics_count);
			if (made.has_physics && physics.empty())
				physics.insert(0);
			const auto listed = words("XPRI");
			if (listed.size() != physics.size() || std::set(listed.begin(), listed.end()) != physics)
				wrong("XPRI");
			if (!made.has_combined)
				return;
			if (!dated("PCMB"))
				wrong("PCMB");
			const auto meshes = words("XCRI");
			if (made.mesh_count == 0)
			{
				if (meshes != std::vector<std::uint32_t>{ 0, 2, 0, 0 })
					wrong("XCRI");
				return;
			}
			const auto start = 2 + made.mesh_count;
			if (meshes.size() != start + 2 * pairs.size() || meshes[0] != made.mesh_count ||
				!std::ranges::equal(std::span(made.meshes, made.mesh_count), std::span(meshes).subspan(2, made.mesh_count), {}, &PvbMesh::key))
				wrong("XCRI");
			for (auto i = start; i < meshes.size(); i += 2)
				if (!pairs.contains({ meshes[i], meshes[i + 1] }))
					wrong("XCRI");
		};
		saved.ForEach("CELL", check);
		saved.ForEach("WRLD", check);
		for (const auto& [form, wanted] : cells)
			if (!wanted.Found)
				fail(std::format("without the cell {:08X}", form));
	}

	void Build::Install(HWND main)
	{
		const auto stop = [&](const char* why)
		{
			std::error_code ignored;
			std::filesystem::remove_all(_folder, ignored);
			throw std::runtime_error(why);
		};
		if (LoadOrder() != _order)
			stop("Other plugins were loaded during the build. Build again.");
		// before the cells are compared and written to, as they can be changed until it succeeds
		for (bool saved = false; !saved;)
			try
			{
				SaveActive(main);
				saved = true;
			}
			catch (const std::exception& e)
			{
				const auto question = std::format("The build is done. {}\n\nCancel drops the build.", e.what());
				if (MessageBoxA(main, question.c_str(), "Previsibine Generator", MB_RETRYCANCEL | MB_ICONWARNING) != IDRETRY)
				{
					Cancel();
					stop("cancelled");
				}
			}
		const Cells cells;
		Snapshot now;
		if (!now.Read(Selection(cells, _order, _forms, _what, _beside), _order, &_ids) || !std::ranges::equal(now.Cells(), _snapshot.Cells(), {}, &Dump, &Dump))
			stop("The cells changed during the build. Build again.");

		const auto date = Today();
		for (const auto& made : Made())
		{
			const auto at = cells.Find(_ids.ToLoadOrder(made.form_id).value_or(0));
			if (!at || !WriteBack(*at->Form, made, _ids, date, _built.at(made.form_id)))
				throw std::runtime_error("The results could not be written to the cells. The log has the reason. Do not save the plugin.");
			_meshes += made.mesh_count;
			_physics += made.physics_count;
		}
		SaveActive(main);
		CheckSaved(date);

		_installing = true;
		_ended = false;
		_thread = std::jthread([this]
		{
			try
			{
				Move();
			}
			catch (const std::exception& e)
			{
				_failure = e.what();
			}
			_ended = true;
		});
	}

	void Build::Move()
	{
		const auto data = CkFolder() / "Data";
		std::vector<std::filesystem::path> files;
		for (const auto& file : std::filesystem::recursive_directory_iterator(_folder))
			if (file.is_regular_file())
				files.push_back(file.path().lexically_relative(_folder));
		for (const auto& path : files)
		{
			const auto file = _folder / path, to = data / path;
			std::filesystem::create_directories(to.parent_path());
			if (const auto error = MoveOver(file, to))
				throw std::runtime_error(std::format("{} is saved, but {} could not be replaced: {}. Move what is in {} to the Data folder by hand.", _plugin,
					to.string(), error.message(), _folder.string()));
			_moved++;
		}
		std::filesystem::remove_all(_folder);
		DropReplaced();
		try
		{
			Remember(files);
		}
		catch (const std::exception& e)
		{
			// the build is whole without
			CKPE::_CONSOLE("[pvb] the next build cannot use this one: %s", e.what());
		}
	}

	void Build::Remember(std::span<const std::filesystem::path> files)
	{
		const auto& output = *Library::Get().Output(_result.get(), 0);
		const Past past(_plugin);
		past.Save(std::as_bytes(std::span(output.state, output.state_len)));

		std::unordered_set<std::string> used;
		for (const auto& path : files)
			used.insert(Past::Key(path));
		for (const auto& path : std::span(output.kept, output.kept_count))
			used.insert(Past::Key(PathOf(path)));
		_kept = output.kept_count;
		Past::CellSet remade, cells;
		for (const auto form : _places)
			cells.insert(form & 0xFFFFFF);
		for (const auto& made : Made())
		{
			cells.insert(made.form_id & 0xFFFFFF);
			if (made.has_combined)
				remade.insert(made.form_id & 0xFFFFFF);
		}
		_removed = past.Update(files, used, remade, cells);
	}

	std::string Build::Report() const
	{
		return std::format("{} cells, {} combined meshes and {} physics references in {:.1f} s; {} saved, {} files put in the Data folder, {} kept as they were, {} old ones removed", Made().size(), _meshes, _physics,
			_seconds, _plugin, Moved(), _kept, _removed);
	}
}
