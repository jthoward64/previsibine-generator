// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "share_geometry.h"

#include <windows.h>

#include <cstring>

namespace pvb
{
	namespace
	{
		decltype(&CreateFileA) nextA;
		decltype(&CreateFileW) nextW;

		constexpr char Suffix[] = " - geometry.csg";
		constexpr std::size_t SuffixLength = sizeof(Suffix) - 1;

		template <class Char>
		DWORD Share(const Char* path, DWORD share) noexcept
		{
			std::size_t length = 0;
			while (path && path[length])
				length++;
			if (length < SuffixLength)
				return share;
			for (std::size_t i = 0; i < SuffixLength; i++)
			{
				const auto c = path[length - SuffixLength + i];
				if ((c >= 'A' && c <= 'Z' ? c + ('a' - 'A') : c) != Suffix[i])
					return share;
			}
			return share | FILE_SHARE_DELETE;
		}

		HANDLE WINAPI OpenA(LPCSTR path, DWORD access, DWORD share, LPSECURITY_ATTRIBUTES security, DWORD how, DWORD flags, HANDLE like)
		{
			return nextA(path, access, Share(path, share), security, how, flags, like);
		}

		HANDLE WINAPI OpenW(LPCWSTR path, DWORD access, DWORD share, LPSECURITY_ATTRIBUTES security, DWORD how, DWORD flags, HANDLE like)
		{
			return nextW(path, access, Share(path, share), security, how, flags, like);
		}

		/// Puts a function in place of one the CK imports by name
		template <class F>
		bool Replace(const char* name, F with, F& next) noexcept
		{
			const auto base = reinterpret_cast<char*>(GetModuleHandleA(nullptr));
			const auto header = reinterpret_cast<const IMAGE_NT_HEADERS*>(base + reinterpret_cast<const IMAGE_DOS_HEADER*>(base)->e_lfanew);
			const auto& imports = header->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT];
			if (!imports.VirtualAddress)
				return false;
			for (auto dll = reinterpret_cast<const IMAGE_IMPORT_DESCRIPTOR*>(base + imports.VirtualAddress); dll->Name; dll++)
			{
				if (!dll->OriginalFirstThunk)
					continue;
				auto names = reinterpret_cast<const IMAGE_THUNK_DATA*>(base + dll->OriginalFirstThunk);
				auto slots = reinterpret_cast<IMAGE_THUNK_DATA*>(base + dll->FirstThunk);
				for (; names->u1.AddressOfData; names++, slots++)
				{
					if (IMAGE_SNAP_BY_ORDINAL(names->u1.Ordinal) || std::strcmp(reinterpret_cast<const IMAGE_IMPORT_BY_NAME*>(base + names->u1.AddressOfData)->Name, name))
						continue;
					DWORD was;
					if (!VirtualProtect(&slots->u1.Function, sizeof(slots->u1.Function), PAGE_READWRITE, &was))
						return false;
					next = reinterpret_cast<F>(slots->u1.Function);
					slots->u1.Function = reinterpret_cast<ULONGLONG>(with);
					VirtualProtect(&slots->u1.Function, sizeof(slots->u1.Function), was, &was);
					return true;
				}
			}
			return false;
		}
	}

	bool ShareGeometryFiles() noexcept
	{
		const bool a = Replace("CreateFileA", &OpenA, nextA), w = Replace("CreateFileW", &OpenW, nextW);
		return a && w;
	}
}
