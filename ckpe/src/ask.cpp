// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "ask.h"

#include <format>

namespace pvb
{
	namespace
	{
		constexpr int Width = 440, Margin = 12, Gap = 6, Line = 20, ButtonWidth = 88, ButtonHeight = 26;
		enum Control : int { Both = 101, OnlyMeshes, OnlyPrevis, More, Marked };

		struct Asked
		{
			const char* Title;
			const Question& Of;
			std::optional<Answer> Out;
		};

		bool Checked(HWND window, int control) { return IsDlgButtonChecked(window, control) == BST_CHECKED; }

		void Update(HWND window, const Question& question)
		{
			const auto marked = question.More && Checked(window, More) ? question.More->Marked : question.Marked;
			const auto text = std::format("Also build previs for {} cell{} marked No Previs, and remove the mark", marked, marked == 1 ? "" : "s");
			SetDlgItemTextA(window, Marked, text.c_str());
			EnableWindow(GetDlgItem(window, Marked), marked && !Checked(window, OnlyMeshes));
		}

		void Fill(HWND window, const Asked& asked)
		{
			SetWindowTextA(window, asked.Title);
			const auto font = GetStockObject(DEFAULT_GUI_FONT);
			int y = Margin;
			const auto add = [&](const char* type, const char* text, DWORD style, int id, int x, int width, int height)
			{
				const auto made = CreateWindowA(type, text, WS_CHILD | WS_VISIBLE | style, x, y, width, height, window, reinterpret_cast<HMENU>(static_cast<INT_PTR>(id)), nullptr, nullptr);
				SendMessageA(made, WM_SETFONT, reinterpret_cast<WPARAM>(font), FALSE);
			};
			constexpr int inner = Width - 2 * Margin;
			const auto choice = [&](const char* text, DWORD style, int id)
			{
				add("BUTTON", text, WS_TABSTOP | style, id, Margin, inner, Line);
				y += Line;
			};

			RECT size{ 0, 0, inner, 0 };
			const auto dc = GetDC(window);
			const auto before = SelectObject(dc, font);
			DrawTextA(dc, asked.Of.Text.c_str(), -1, &size, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
			SelectObject(dc, before);
			ReleaseDC(window, dc);
			add("STATIC", asked.Of.Text.c_str(), SS_NOPREFIX, -1, Margin, inner, size.bottom);
			y += size.bottom + 2 * Gap;

			choice("Combined meshes and previs", BS_AUTORADIOBUTTON | WS_GROUP, Both);
			choice("Only combined meshes. The cells are marked No Previs", BS_AUTORADIOBUTTON, OnlyMeshes);
			choice("Only previs, for the combined meshes there are", BS_AUTORADIOBUTTON, OnlyPrevis);
			CheckRadioButton(window, Both, OnlyPrevis, Both);
			y += Gap;
			const auto& more = asked.Of.More;
			if (more)
			{
				choice(more->Text.c_str(), BS_AUTOCHECKBOX | WS_GROUP, More);
				CheckDlgButton(window, More, BST_CHECKED);
			}
			if (asked.Of.Marked || (more && more->Marked))
			{
				choice("", BS_AUTOCHECKBOX | WS_GROUP, Marked);
				Update(window, asked.Of);
			}
			y += Gap;
			add("BUTTON", "Build", WS_TABSTOP | WS_GROUP | BS_DEFPUSHBUTTON, IDOK, Width - Margin - 2 * ButtonWidth - Gap, ButtonWidth, ButtonHeight);
			add("BUTTON", "Cancel", WS_TABSTOP, IDCANCEL, Width - Margin - ButtonWidth, ButtonWidth, ButtonHeight);
			y += ButtonHeight + Margin;

			RECT around, frame{ 0, 0, Width, y };
			GetWindowRect(GetWindow(window, GW_OWNER), &around);
			AdjustWindowRect(&frame, static_cast<DWORD>(GetWindowLongPtrA(window, GWL_STYLE)), FALSE);
			const int width = frame.right - frame.left, height = frame.bottom - frame.top;
			SetWindowPos(window, nullptr, (around.left + around.right - width) / 2, (around.top + around.bottom - height) / 2, width, height, SWP_NOZORDER);
			SetFocus(GetDlgItem(window, IDOK));
		}

		INT_PTR CALLBACK Proc(HWND window, UINT message, WPARAM wParam, LPARAM lParam)
		{
			if (message == WM_INITDIALOG)
			{
				SetWindowLongPtrA(window, DWLP_USER, lParam);
				Fill(window, *reinterpret_cast<const Asked*>(lParam));
				return FALSE;
			}
			if (message != WM_COMMAND)
				return FALSE;
			auto& asked = *reinterpret_cast<Asked*>(GetWindowLongPtrA(window, DWLP_USER));
			switch (LOWORD(wParam))
			{
			case IDOK:
				asked.Out = Answer{ { !Checked(window, OnlyPrevis), !Checked(window, OnlyMeshes), Checked(window, Marked) }, Checked(window, More) };
				[[fallthrough]];
			case IDCANCEL:
				EndDialog(window, 0);
				return TRUE;
			case Both:
			case OnlyMeshes:
			case OnlyPrevis:
			case More:
				Update(window, asked.Of);
				return TRUE;
			default:
				return FALSE;
			}
		}
	}

	std::optional<Answer> Ask(HWND owner, const char* title, const Question& question)
	{
		// with no menu, class and title
		alignas(DWORD) const struct
		{
			DLGTEMPLATE Window;
			WORD None[3];
		} form{ { .style = WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME }, {} };
		Asked asked{ title, question, {} };
		DialogBoxIndirectParamA(nullptr, &form.Window, owner, &Proc, reinterpret_cast<LPARAM>(&asked));
		return asked.Out;
	}
}
