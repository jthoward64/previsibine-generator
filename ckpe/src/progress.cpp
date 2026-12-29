// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "progress.h"

#include <format>

#include <CKPE.Common.LogWindow.h>

namespace pvb
{
	namespace
	{
		using namespace CKPE;

		constexpr auto ClassName = "PvbProgress";
		constexpr int Width = 420, Height = 96, Margin = 12, ButtonWidth = 88, ButtonHeight = 26;

		struct Progress
		{
			std::string Cells;
			std::unique_ptr<Build> Of;
			ULONGLONG Start;
			HWND Window, Text, Button;
		};
		std::unique_ptr<Progress> shown;

		void Update()
		{
			const auto& build = *shown->Of;
			const auto seconds = (GetTickCount64() - shown->Start) / 1000;
			const auto text = build.Installing() ? std::format("The plugin is saved. {} of {} files moved to the Data folder", build.Moved(), build.Files()) :
				build.Cancelled()                ? std::string("Cancelling once the file in progress is done...") :
												   std::format("{} files made, {}:{:02}", build.Files(), seconds / 60, seconds % 60);
			SetWindowTextA(shown->Text, text.c_str());
		}

		void Open(HWND owner);

		void End()
		{
			// the CK does not save while it is open
			auto ended = std::move(shown);
			const auto owner = GetWindow(ended->Window, GW_OWNER);
			DestroyWindow(ended->Window);
			auto& build = *ended->Of;
			auto failure = build.Failure();
			if (failure.empty())
			{
				if (build.Installing())
				{
					_CONSOLE("[pvb] built %s: %s", ended->Cells.c_str(), build.Report().c_str());
					return;
				}
				try
				{
					build.Install(owner);
					shown = std::move(ended);
					Open(owner);
					return;
				}
				catch (const std::exception& e)
				{
					failure = e.what();
				}
			}
			_CONSOLE("[pvb] did not build %s: %s", ended->Cells.c_str(), failure.c_str());
			if (!build.Cancelled())
				MessageBoxA(owner, failure.c_str(), ended->Cells.c_str(), MB_OK | MB_ICONERROR);
		}

		LRESULT CALLBACK Proc(HWND window, UINT message, WPARAM wParam, LPARAM lParam)
		{
			const bool cancel = message == WM_CLOSE || (message == WM_COMMAND && LOWORD(wParam) == IDCANCEL);
			if (shown && (cancel || message == WM_TIMER))
			{
				if (cancel && !shown->Of->Installing())
				{
					shown->Of->Cancel();
					EnableWindow(shown->Button, FALSE);
				}
				if (shown->Of->Ended())
					End();
				else
					Update();
				return 0;
			}
			return DefWindowProcA(window, message, wParam, lParam);
		}

		void Open(HWND owner)
		{
			HMODULE module = nullptr;
			GetModuleHandleExA(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, reinterpret_cast<LPCSTR>(&Proc), &module);
			const WNDCLASSA type{ .lpfnWndProc = &Proc, .hInstance = module, .hCursor = LoadCursorA(nullptr, IDC_ARROW), .hbrBackground = GetSysColorBrush(COLOR_BTNFACE), .lpszClassName = ClassName };
			RegisterClassA(&type);

			RECT around, frame{ 0, 0, Width, Height };
			GetWindowRect(owner, &around);
			constexpr DWORD style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
			AdjustWindowRect(&frame, style, FALSE);
			const int width = frame.right - frame.left, height = frame.bottom - frame.top;
			shown->Window = CreateWindowA(ClassName, ("Building " + shown->Cells).c_str(), style, (around.left + around.right - width) / 2,
				(around.top + around.bottom - height) / 2, width, height, owner, nullptr, module, nullptr);
			shown->Text = CreateWindowA("STATIC", "", WS_CHILD | WS_VISIBLE, Margin, Margin, Width - 2 * Margin, 20, shown->Window, nullptr, module, nullptr);
			shown->Button = CreateWindowA("BUTTON", "Cancel", WS_CHILD | WS_VISIBLE | WS_TABSTOP, Width - Margin - ButtonWidth, Height - Margin - ButtonHeight,
				ButtonWidth, ButtonHeight, shown->Window, reinterpret_cast<HMENU>(static_cast<INT_PTR>(IDCANCEL)), module, nullptr);
			const auto font = reinterpret_cast<WPARAM>(GetStockObject(DEFAULT_GUI_FONT));
			SendMessageA(shown->Text, WM_SETFONT, font, FALSE);
			SendMessageA(shown->Button, WM_SETFONT, font, FALSE);
			EnableWindow(shown->Button, !shown->Of->Installing());
			Update();
			SetTimer(shown->Window, 1, 250, nullptr);
			ShowWindow(shown->Window, SW_SHOW);
		}
	}

	void ShowProgress(HWND owner, std::string cells, std::unique_ptr<Build> build)
	{
		shown = std::make_unique<Progress>(std::move(cells), std::move(build), GetTickCount64());
		Open(owner);
	}

	bool ShowProgress()
	{
		if (shown)
			SetForegroundWindow(shown->Window);
		return shown != nullptr;
	}
}
