// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "build.h"

#include <windows.h>

#include <chrono>
#include <format>
#include <fstream>

#include "first_failure.h"
#include "game_files.h"
#include "plugin_file.h"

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
			decltype(&pvb_ref_combinable) Combinable;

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
				find(Combinable, "pvb_ref_combinable");
			}
		};

		PvbStr Str(std::string_view text) { return { reinterpret_cast<const std::uint8_t*>(text.data()), text.size() }; }
	}

	Build::Build(const CKPE::Fallout4::EditorAPI::Forms::TESObjectCELL& interior, std::string name) :
		_name(std::move(name))
	{
		const auto& library = Library::Get();
		const auto active = _order.Active();
		if (!active)
			throw std::runtime_error("No plugin is active. Set one as the active file, or save a new one, and load it.");
		_plugin = active->Name;
		const FileIds ids(_order, *active, PluginFile(CkFolder() / "Data" / _plugin).Masters());

		// what the files name must have a number in the plugin
		Snapshot loaded;
		if (!loaded.Read(interior, _order) || !_snapshot.Read(interior, _order, &ids))
			throw std::runtime_error("The cell could not be read. The log has the reason.");
		const auto needs = [&](std::uint32_t form)
		{
			if (ids.FromLoadOrder(form) >= PVB_UNNAMED)
			{
				const auto owner = _order.OwnerOf(form);
				throw std::runtime_error(std::format("{} does not have {} as a master, which {:08X} is from.", _plugin, owner ? owner->Name : "the plugin", form));
			}
		};
		const auto& cell = loaded.Cell();
		needs(cell.form_id);
		for (const auto& ref : std::span(cell.refs, cell.ref_count))
			if (library.Combinable(&ref))
				needs(ref.form_id);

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
			_succeeded = true;
		}
		catch (const std::exception& e)
		{
			_report = e.what();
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
		const std::unique_ptr<PvbResult, decltype(library.FreeResult)> result(made, library.FreeResult);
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

		const auto& out = library.Output(result.get(), 0)->cells[0];
		_report = std::format("{} combined meshes and {} physics references in {:.1f} s; {} files in {}", out.mesh_count, out.physics_count,
			std::chrono::duration<double>(std::chrono::steady_clock::now() - start).count(), _files.load(), _folder.string());
	}
}
