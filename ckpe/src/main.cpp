// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include <windows.h>

#include <CKPE.Common.LogWindow.h>
#include <CKPE.Common.Relocation.h>
#include <CKPE.Logger.h>
#include <CKPE.Module.h>
#include <CKPE.PluginAPI.PluginAPI.h>
#include <EditorAPI/IDs.h>
#include <EditorAPI/T/TES.h>
#include <EditorAPI/T/TESObjectCELL.h>
#include <EditorAPI/T/TESWorldSpace.h>

#include <format>
#include <fstream>
#include <memory>
#include <vector>

#include "active_plugin.h"
#include "ask.h"
#include "build.h"
#include "cells.h"
#include "guard.h"
#include "progress.h"
#include "share_geometry.h"
#include "snapshot.h"

namespace
{
	using namespace CKPE;
	using namespace CKPE::Fallout4;

	// MainWindow::UI_EXTMENU_ID of CKPE.Fallout4
	constexpr UINT ExtensionsMenu = 51001;
	constexpr UINT LogCellItem = 52001;
	constexpr UINT DumpCellItem = 52002;
	constexpr UINT BuildCellItem = 52003;
	constexpr UINT BuildPluginItem = 52004;
	constexpr auto DumpFile = "pvb-cell.tsv";

	WNDPROC NextProc = nullptr;

	struct CurrentCell
	{
		/// The interior, or the worldspace
		const EditorAPI::Forms::TESForm* Form;
		bool Interior;
		int X, Y;

		std::string Name() const
		{
			const auto name = Form->GetFormEditorID();
			return Interior ? name : std::format("{} {}, {}", name, X, Y);
		}
	};

	/// Whether a cell is open
	bool ReadCurrentCell(CurrentCell& out)
	{
		const auto tes = *Common::Relocation<EditorAPI::TES**>(EditorAPI::IDs::TES::Singleton).Get();
		if (!tes)
			return false;
		out.Interior = tes->interiorCell != nullptr;
		out.Form = tes->interiorCell;
		if (!out.Interior && !tes->Empty())
		{
			out.Form = tes->worldSpace;
			out.X = tes->gridCell[0].X;
			out.Y = tes->gridCell[0].Y;
		}
		return out.Form != nullptr;
	}

	/// 0 if no plugin has the cell
	std::uint32_t FormOf(const CurrentCell& cell, const pvb::Cells& cells)
	{
		if (cell.Interior)
			return cell.Form->GetFormID();
		const auto at = cells.Find(static_cast<const pvb::World*>(cell.Form), { cell.X, cell.Y });
		return at ? at->Form->GetFormID() : 0;
	}

	void LogCurrentCell()
	{
		if (CurrentCell cell{}; ReadCurrentCell(cell))
			_CONSOLE("[pvb] %s %s [%08X]", cell.Interior ? "interior" : "exterior", cell.Name().c_str(), FormOf(cell, pvb::Cells()));
		else
			_CONSOLE("[pvb] no cell is open");
	}

	void DumpCurrentCell()
	{
		CurrentCell cell{};
		if (!ReadCurrentCell(cell))
		{
			_CONSOLE("[pvb] no cell is open");
			return;
		}
		const auto start = GetTickCount64();
		const pvb::LoadOrder order;
		const pvb::Cells cells;
		const auto form = FormOf(cell, cells);
		pvb::Snapshot snapshot;
		if (!snapshot.Read(pvb::Selection(cells, order, { &form, 1 }), order))
		{
			_CONSOLE("[pvb] could not read %s", cell.Name().c_str());
			return;
		}
		const auto took = GetTickCount64() - start;
		std::ofstream out(DumpFile, std::ios::binary);
		std::size_t refs = 0, markers = 0;
		for (const auto& read : snapshot.Cells())
		{
			out << pvb::Dump(read);
			refs += read.ref_count;
			markers += read.marker_count;
		}
		if (out << std::flush)
			_CONSOLE("[pvb] read %s in %llu ms: %zu cells, %zu references, %zu room and portal markers; written to %s", cell.Name().c_str(), took, snapshot.Cells().size(),
				refs, markers, DumpFile);
		else
			_CONSOLE("[pvb] could not write %s", DumpFile);
	}

	constexpr auto Title = "Previsibine Generator";
	constexpr auto WhatHappens = "The active plugin is saved before the build and again after it, with the results. The files go to the Data folder, over those already there.";

	void StartBuild(HWND window, const std::string& name, std::vector<std::uint32_t> forms, pvb::Parts what)
	{
		try
		{
			pvb::ShowProgress(window, name, std::make_unique<pvb::Build>(window, std::move(forms), what));
		}
		catch (const std::exception& e)
		{
			_CONSOLE("[pvb] could not build %s: %s", name.c_str(), e.what());
			MessageBoxA(window, e.what(), Title, MB_OK | MB_ICONERROR);
		}
	}

	void BuildCurrentCell(HWND window)
	{
		if (pvb::ShowProgress())
			return;
		CurrentCell cell{};
		if (!ReadCurrentCell(cell))
		{
			MessageBoxA(window, "Open a cell first.", Title, MB_OK | MB_ICONINFORMATION);
			return;
		}
		const auto name = (cell.Interior ? "" : "the cluster of ") + cell.Name();
		const pvb::Cells cells;
		const auto form = FormOf(cell, cells);
		const auto marked = pvb::Selection(cells, pvb::LoadOrder(), { &form, 1 }).Marked();
		if (const auto answer = pvb::Ask(window, Title, { std::format("What to build for {}?\n\nCombined meshes are also built again for other built cells of the plugin that have changed.\n\n{}", name, WhatHappens), marked }))
			StartBuild(window, name, { form }, answer->What);
	}

	std::string Count(std::size_t interiors, std::size_t clusters)
	{
		return std::format("{} interior{} and {} exterior cluster{}", interiors, interiors == 1 ? "" : "s", clusters, clusters == 1 ? "" : "s");
	}

	void BuildActivePlugin(HWND window)
	{
		if (pvb::ShowProgress())
			return;
		if (MessageBoxA(window, "Save the active plugin and look for its cells?\n\nYou are asked again before anything is built.", Title, MB_OKCANCEL | MB_ICONQUESTION) != IDOK)
			return;
		try
		{
			const auto plugin = pvb::SaveActive(window);
			const pvb::LoadOrder order;
			pvb::ActiveCells found(order);
			auto all = found.Built;
			all.insert(all.end(), found.New.begin(), found.New.end());

			const pvb::Cells cells;
			const pvb::Selection built(cells, order, found.Built), both(cells, order, all);
			const auto interiors = both.Interiors() - built.Interiors(), clusters = both.Clusters() - built.Clusters();
			const bool any = !built.All().empty(), more = interiors + clusters != 0;
			if (!any && !more)
			{
				MessageBoxA(window, std::format("{} has no cells to build.", plugin).c_str(), Title, MB_OK | MB_ICONINFORMATION);
				return;
			}
			const auto& first = any ? built : both;
			pvb::Question question{ std::format("What to build for the cells of {}?\n\n{} {}.\n\n{}", plugin, Count(first.Interiors(), first.Clusters()),
				any ? "have combined meshes or previs already" : "have no combined meshes or previs yet", WhatHappens), first.Marked() };
			if (any && more)
				question.More = { std::format("Also {} that have none yet", Count(interiors, clusters)), both.Marked() };
			if (const auto answer = pvb::Ask(window, Title, question))
				StartBuild(window, "the cells of " + plugin, any && !answer->More ? found.Built : all, answer->What);
		}
		catch (const std::exception& e)
		{
			_CONSOLE("[pvb] could not look for the cells: %s", e.what());
			MessageBoxA(window, e.what(), Title, MB_OK | MB_ICONERROR);
		}
	}

	LRESULT CALLBACK MainProc(HWND window, UINT message, WPARAM wParam, LPARAM lParam)
	{
		if (message == WM_COMMAND && LOWORD(wParam) == LogCellItem)
		{
			pvb::Guarded("logging the cell", &LogCurrentCell);
			return 0;
		}
		if (message == WM_COMMAND && LOWORD(wParam) == DumpCellItem)
		{
			pvb::Guarded("reading the cell", &DumpCurrentCell);
			return 0;
		}
		if (message == WM_COMMAND && LOWORD(wParam) == BuildCellItem)
		{
			pvb::Guarded("the build", [&] { BuildCurrentCell(window); });
			return 0;
		}
		if (message == WM_COMMAND && LOWORD(wParam) == BuildPluginItem)
		{
			pvb::Guarded("the build", [&] { BuildActivePlugin(window); });
			return 0;
		}
		return CallWindowProcA(NextProc, window, message, wParam, lParam);
	}

	/// The main window once it has CKPE's menu
	HWND FindMainWindow()
	{
		HWND found = nullptr;
		EnumWindows(
			[](HWND window, LPARAM out) -> BOOL
			{
				DWORD process = 0;
				GetWindowThreadProcessId(window, &process);
				const auto menu = process == GetCurrentProcessId() ? GetMenu(window) : nullptr;
				MENUITEMINFOA info{ .cbSize = sizeof(info), .fMask = MIIM_SUBMENU };
				if (!menu || !GetMenuItemInfoA(menu, ExtensionsMenu, FALSE, &info) || !info.hSubMenu)
					return TRUE;
				*reinterpret_cast<HWND*>(out) = window;
				return FALSE;
			},
			reinterpret_cast<LPARAM>(&found));
		return found;
	}

	DWORD WINAPI AddMenu(void*)
	{
		HWND window;
		while (!(window = FindMainWindow()))
			Sleep(100);

		const auto menu = GetMenu(window);
		for (const auto item : { LogCellItem, DumpCellItem, BuildCellItem, BuildPluginItem })
		{
			if (GetMenuState(menu, item, MF_BYCOMMAND) != static_cast<UINT>(-1))
			{
				_ERROR("[pvb] menu id %u is taken", item);
				return 1;
			}
		}
		MENUITEMINFOA info{ .cbSize = sizeof(info), .fMask = MIIM_SUBMENU };
		GetMenuItemInfoA(menu, ExtensionsMenu, FALSE, &info);

		NextProc = reinterpret_cast<WNDPROC>(GetWindowLongPtrA(window, GWLP_WNDPROC));
		SetWindowLongPtrA(window, GWLP_WNDPROC, reinterpret_cast<LONG_PTR>(&MainProc));
		AppendMenuA(info.hSubMenu, MF_SEPARATOR, 0, nullptr);
		AppendMenuA(info.hSubMenu, MF_STRING, LogCellItem, "Previsibines: Log Current Cell");
		AppendMenuA(info.hSubMenu, MF_STRING, DumpCellItem, "Previsibines: Dump Current Cell");
		AppendMenuA(info.hSubMenu, MF_STRING, BuildCellItem, "Previsibines: Build Current Cell or Cluster");
		AppendMenuA(info.hSubMenu, MF_STRING, BuildPluginItem, "Previsibines: Build Cells of Active Plugin");
		_MESSAGE("[pvb] menu added");
		return 0;
	}
}

extern "C"
{
	// read from the file before the DLL runs, so it must be constant
	__declspec(dllexport) constinit PluginAPI::CKPEPluginVersionData CKPEPlugin_Version{
		.DataVersion = PluginAPI::CKPEPluginVersionData::kVersion,
		.PluginVersion = 1,
		.Name = "Previsibine Generator",
		.Author = "Tag Howard",
		.Game = PluginAPI::CKPEPluginVersionData::kGameFallout4,
		.CommLibVersionRequired = 0,
		.CompatibleVersions = { MAKE_EXE_VERSION_EX(1, 10, 162, 0) },
		.Flags = 0,
		.Reserved = {},
	};

	__declspec(dllexport) bool CKPEPlugin_HasDependencies() noexcept { return false; }

	__declspec(dllexport) std::uint32_t CKPEPlugin_GetDependCount() noexcept { return 0; }

	__declspec(dllexport) const char* CKPEPlugin_GetDependAt(std::uint32_t) noexcept { return nullptr; }

	__declspec(dllexport) bool CKPEPlugin_Load(const PluginAPI::CKPEPluginInterface*) noexcept
	{
		if (!pvb::ShareGeometryFiles())
			_WARNING("[pvb] geometry files the Creation Kit has open cannot be replaced");
		const auto thread = CreateThread(nullptr, 0, &AddMenu, nullptr, 0, nullptr);
		if (!thread)
			return false;
		CloseHandle(thread);
		return true;
	}
}
