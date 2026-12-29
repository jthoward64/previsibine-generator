// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "build.h"

#include <windows.h>

#include <chrono>
#include <algorithm>
#include <format>
#include <fstream>
#include <set>

#include <EditorAPI/T/TESObjectCELL.h>

#include "first_failure.h"
#include "game_files.h"
#include "write_back.h"

namespace pvb
{
	namespace
	{
		constexpr auto StagingFolder = L"pvb-staging";

		/// The generator, loaded at the first build
		struct Library
		{
			decltype(&pvb_run) Run;
			decltype(&pvb_result_output) Output;
			decltype(&pvb_result_free) FreeResult;
			decltype(&pvb_error_message) Message;
			decltype(&pvb_error_free) FreeError;

			static const Library& Get()
			{
				static const Library library;
				return library;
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
				find(Run, "pvb_run");
				find(Output, "pvb_result_output");
				find(FreeResult, "pvb_result_free");
				find(Message, "pvb_error_message");
				find(FreeError, "pvb_error_free");
			}
		};

		/// Saves the active plugin and returns its name
		std::string SaveActive(HWND main)
		{
			// File > Save
			constexpr WPARAM SaveItem = 40127;
			const auto active = [order = LoadOrder()] { return order.Active() ? order.Active()->Name : std::string(); }();
			if (active.empty())
				throw std::runtime_error("No plugin is active. Set one as the active file, or save a new one, and load it.");
			const auto path = CkFolder() / "Data" / active;
			std::error_code missing;
			const auto before = std::filesystem::last_write_time(path, missing);
			SendMessageA(main, WM_COMMAND, SaveItem, 0);
			if (std::error_code error; std::filesystem::last_write_time(path, error) == before || error)
				throw std::runtime_error(std::format("{} could not be saved.", active));
			return active;
		}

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
	}

	Build::Build(HWND main, const Cell& interior, std::string name) :
		_name(std::move(name)), _plugin(SaveActive(main)), _ids(_order, *_order.Active(), _order.MastersOnSave()), _cell(interior.GetFormID())
	{
		Library::Get();
		const PluginFile saved(CkFolder() / "Data" / _plugin);
		if (saved.Masters() != _order.MastersOnSave())
			throw std::runtime_error(std::format("{} was saved with other masters than the plugins that are loaded.", _plugin));
		if (const auto owner = _order.OwnerOf(_cell); !owner || owner->Light())
			throw std::runtime_error(std::format("{} belongs to a light plugin. The game finds no combined meshes and previs for its cells.", _name));
		CheckOthers(saved);
		if (!_snapshot.Read(interior, _order, &_ids))
			throw std::runtime_error("The cell could not be read. The log has the reason.");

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
		auto cell = _snapshot.Cell();
		cell.precombine = cell.previs = true;
		const PvbPatch patch{ .plugin = Str(_plugin), .cells = &cell, .cell_count = 1, .files = sink };

		PvbResult* made = nullptr;
		PvbError* error = nullptr;
		const auto done = library.Run(&patch, 1, &assets, nullptr, 0, &made, &error);
		_result = std::shared_ptr<PvbResult>(made, library.FreeResult);
		const std::unique_ptr<PvbError, decltype(library.FreeError)> why(error, library.FreeError);
		if (!done && _cancelled)
			throw std::runtime_error("cancelled");
		if (const auto failure = context.Failure.Reason(); !failure.empty())
			throw std::runtime_error(failure);
		// a file that cannot be read is to the generator as one that is not there
		if (const auto failure = files.Failure(); !failure.empty())
			throw std::runtime_error(failure);
		if (!done)
		{
			const auto text = library.Message(why.get());
			throw std::runtime_error(std::string(reinterpret_cast<const char*>(text.ptr), text.len));
		}

		_seconds = std::chrono::duration<double>(std::chrono::steady_clock::now() - start).count();
	}

	const PvbCellOut& Build::Made() const
	{
		return Library::Get().Output(_result.get(), 0)->cells[0];
	}

	void Build::CheckOthers(const PluginFile& plugin) const
	{
		const auto vis = CkFolder() / "Data" / "Vis";
		plugin.ForEach("CELL", [&](const PluginFile::Record& record)
		{
			const auto form = _ids.ToLoadOrder(record.Form);
			if (record.Type != "CELL" || !form || *form == _cell || record.Field("VISI").empty())
				return;
			// what a cell has from another plugin is in archives
			if (std::filesystem::exists(vis / _order.OwnerOf(*form)->Name / std::format("{:08x}.uvd", record.Form & 0xFFFFFF)))
				throw std::runtime_error(std::format("{} already has previs for the cell {:08X}, and its cells share one geometry file. "
					"For now a plugin can have only one interior built here.", _plugin, *form));
		});
	}

	void Build::CheckSaved(std::uint16_t date) const
	{
		const auto& made = Made();
		std::vector<std::uint32_t> keys;
		std::set<std::pair<std::uint32_t, std::uint32_t>> pairs;
		std::set<std::uint32_t> combined;
		for (const auto& mesh : std::span(made.meshes, made.mesh_count))
		{
			keys.push_back(mesh.key);
			for (const auto ref : std::span(mesh.refs, mesh.ref_count))
			{
				pairs.emplace(ref, mesh.key);
				combined.insert(ref);
			}
		}
		const std::set physics(made.physics, made.physics + made.physics_count);

		const PluginFile saved(CkFolder() / "Data" / _plugin);
		const auto fail = [&](std::string_view what) { throw std::runtime_error(std::format("{} was saved, but {}.", _plugin, what)); };
		if (saved.Masters() != _order.MastersOnSave())
			fail("with other masters than before");
		bool found = false;
		saved.ForEach("CELL", [&](const PluginFile::Record& record)
		{
			if (combined.contains(record.Form) && (record.Form >> 24) == (made.form_id >> 24) && (record.Date == 0 || record.Date > date))
				fail(std::format("the reference {:08X} is not dated, so the game would not use the combined meshes", record.Form));
			if (record.Type != "CELL" || record.Form != made.form_id)
				return;
			found = true;
			for (const auto field : { "PCMB", "VISI" })
				if (const auto data = record.Field(field); data.size() != sizeof(date) || pvb::Read<std::uint16_t>(data, 0) != date)
					fail(std::format("its cell has not the {} of the build", field));
			const auto words = [&](std::string_view field)
			{
				const auto data = record.Field(field);
				std::vector<std::uint32_t> out(data.size() / 4);
				std::memcpy(out.data(), data.data(), out.size() * 4);
				return out;
			};
			const auto listed = words("XPRI");
			const bool none = physics.empty() && listed == std::vector<std::uint32_t>{ 0 };
			if (!none && (listed.size() != physics.size() || std::set(listed.begin(), listed.end()) != physics))
				fail("its cell has not the XPRI of the build");
			const auto meshes = words("XCRI");
			const auto start = 2 + keys.size();
			if (meshes.size() != start + 2 * pairs.size() || meshes[0] != keys.size() || !std::equal(keys.begin(), keys.end(), meshes.begin() + 2))
				fail("its cell has not the combined meshes of the build");
			for (auto at = start; at < meshes.size(); at += 2)
				if (!pairs.contains({ meshes[at], meshes[at + 1] }))
					fail(std::format("the XCRI of its cell names {:08X}, which the build does not", meshes[at]));
		});
		if (!found)
			fail("without the cell");
	}

	std::string Build::Install(HWND main, Cell* open)
	{
		const auto stop = [&](const char* why)
		{
			std::error_code ignored;
			std::filesystem::remove_all(_folder, ignored);
			throw std::runtime_error(why);
		};
		if (!open || open->GetFormID() != _cell || LoadOrder() != _order)
			stop("The cell was closed during the build. Open it and build again.");
		Snapshot now;
		if (!now.Read(*open, _order, &_ids) || Dump(now.Cell()) != Dump(_snapshot.Cell()))
			stop("The cell changed during the build. Build it again.");

		const auto date = Today();
		const auto& made = Made();
		if (!WriteBack(*open, made, _ids, date))
			throw std::runtime_error("The results could not be written to the cell. The log has the reason. Do not save the plugin.");
		SaveActive(main);
		CheckSaved(date);

		const auto data = CkFolder() / "Data";
		std::vector<std::filesystem::path> files;
		for (const auto& file : std::filesystem::recursive_directory_iterator(_folder))
			if (file.is_regular_file())
				files.push_back(file.path());
		for (const auto& file : files)
		{
			const auto to = data / file.lexically_relative(_folder);
			std::filesystem::create_directories(to.parent_path());
			if (const auto error = MoveOver(file, to))
				throw std::runtime_error(std::format("{} is saved, but {} could not be replaced: {}. Move what is in {} to the Data folder by hand.", _plugin,
					to.string(), error.message(), _folder.string()));
		}
		std::filesystem::remove_all(_folder);
		DropReplaced();
		return std::format("{} combined meshes and {} physics references in {:.1f} s; {} saved, {} files in the Data folder", made.mesh_count, made.physics_count,
			_seconds, _plugin, files.size());
	}
}
