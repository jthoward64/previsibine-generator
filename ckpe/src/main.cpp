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

#include <format>
#include <fstream>
#include <memory>

#include "build.h"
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
	constexpr auto DumpFile = "pvb-cell.tsv";

	WNDPROC NextProc = nullptr;

	struct CurrentCell
	{
		bool Interior;
		const EditorAPI::Forms::TESForm* Form;
		int X, Y;
		char Name[128];
	};

	/// Whether a cell is open; plain memory reads, as a layout that does not fit must not end the CK
	bool ReadCurrentCell(CurrentCell& out) noexcept
	{
		__try
		{
			const auto tes = *Common::Relocation<EditorAPI::TES**>(EditorAPI::IDs::TES::Singleton).Get();
			if (!tes)
				return false;
			const EditorAPI::Forms::TESForm* form = tes->interiorCell;
			out.Interior = form != nullptr;
			if (!form)
			{
				if (tes->Empty())
					return false;
				form = tes->worldSpace;
				out.X = tes->gridCell[0].X;
				out.Y = tes->gridCell[0].Y;
			}
			if (!form)
				return false;
			out.Form = form;
			const auto name = form->GetFormEditorID();
			strncpy_s(out.Name, name ? name : "", _TRUNCATE);
			return true;
		}
		__except (EXCEPTION_EXECUTE_HANDLER)
		{
			_ERROR("[pvb] exception %08X while reading the current cell", GetExceptionCode());
			return false;
		}
	}

	void LogCurrentCell()
	{
		CurrentCell cell{};
		if (!ReadCurrentCell(cell))
			_CONSOLE("[pvb] no cell is open");
		else if (cell.Interior)
			_CONSOLE("[pvb] interior %s [%08X]", cell.Name, cell.Form->GetFormID());
		else
			_CONSOLE("[pvb] exterior %d, %d in %s [%08X]", cell.X, cell.Y, cell.Name, cell.Form->GetFormID());
	}

	EditorAPI::Forms::TESObjectCELL* OpenInterior()
	{
		CurrentCell cell{};
		return ReadCurrentCell(cell) && cell.Interior ? const_cast<EditorAPI::Forms::TESObjectCELL*>(static_cast<const EditorAPI::Forms::TESObjectCELL*>(cell.Form)) : nullptr;
	}

	void DumpCurrentCell()
	{
		CurrentCell cell{};
		if (!ReadCurrentCell(cell) || !cell.Interior)
		{
			_CONSOLE("[pvb] no interior is open");
			return;
		}
		const auto start = GetTickCount64();
		pvb::Snapshot snapshot;
		if (!snapshot.Read(*static_cast<const EditorAPI::Forms::TESObjectCELL*>(cell.Form), pvb::LoadOrder()))
		{
			_CONSOLE("[pvb] could not read %s", cell.Name);
			return;
		}
		const auto took = GetTickCount64() - start;
		const auto& read = snapshot.Cell();
		std::ofstream out(DumpFile, std::ios::binary);
		if (out << pvb::Dump(read) << std::flush)
			_CONSOLE("[pvb] read %s in %llu ms: %zu references, %zu room and portal markers; written to %s", cell.Name, took, read.ref_count, read.marker_count, DumpFile);
		else
			_CONSOLE("[pvb] could not write %s", DumpFile);
	}

	void BuildCurrentCell(HWND window)
	{
		constexpr auto Title = "Previsibine Generator";
		if (pvb::ShowProgress())
			return;
		CurrentCell cell{};
		if (!ReadCurrentCell(cell) || !cell.Interior)
		{
			MessageBoxA(window, "Open an interior first.", Title, MB_OK | MB_ICONINFORMATION);
			return;
		}
		const auto question = std::format("Build combined meshes and previs for {}?\n\nThe active plugin is saved before the build and again after it, "
			"with the results. The files go to the Data folder, over those already there.", cell.Name);
		if (MessageBoxA(window, question.c_str(), Title, MB_OKCANCEL | MB_ICONQUESTION) != IDOK)
			return;
		// the message box lets the CK go on, so another cell can be open
		CurrentCell now{};
		if (!ReadCurrentCell(now) || now.Form != cell.Form)
			return;
		try
		{
			pvb::ShowProgress(window, cell.Name, std::make_unique<pvb::Build>(window, *OpenInterior(), cell.Name), &OpenInterior);
		}
		catch (const std::exception& e)
		{
			_CONSOLE("[pvb] could not build %s: %s", cell.Name, e.what());
			MessageBoxA(window, e.what(), Title, MB_OK | MB_ICONERROR);
		}
	}

	LRESULT CALLBACK MainProc(HWND window, UINT message, WPARAM wParam, LPARAM lParam)
	{
		if (message == WM_COMMAND && LOWORD(wParam) == LogCellItem)
		{
			LogCurrentCell();
			return 0;
		}
		if (message == WM_COMMAND && LOWORD(wParam) == DumpCellItem)
		{
			DumpCurrentCell();
			return 0;
		}
		if (message == WM_COMMAND && LOWORD(wParam) == BuildCellItem)
		{
			BuildCurrentCell(window);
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
		for (const auto item : { LogCellItem, DumpCellItem, BuildCellItem })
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
		AppendMenuA(info.hSubMenu, MF_STRING, DumpCellItem, "Previsibines: Dump Current Interior");
		AppendMenuA(info.hSubMenu, MF_STRING, BuildCellItem, "Previsibines: Build Current Interior");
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
