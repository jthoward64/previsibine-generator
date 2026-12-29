// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "settings.h"

#include <algorithm>
#include <charconv>
#include <format>
#include <stdexcept>

namespace pvb
{
	namespace
	{
		class Parser
		{
		public:
			explicit Parser(std::string_view text) : _text(text)
			{
				if (_text.starts_with("\xEF\xBB\xBF"))
					_at = 3;
			}

			Settings File()
			{
				Settings out;
				Object([&](const std::string& key)
				{
					if (key != "\"set\"")
						Fail(std::format("{} is not used here, only \"set\" is", key));
					Object([&](const std::string& name)
					{
						auto value = Value();
						out.emplace_back(name.substr(1, name.size() - 2), std::move(value));
					});
				});
				if (Next() != '\0')
					Fail("there is more after the end");
				return out;
			}

		private:
			[[noreturn]] void Fail(std::string_view what) const
			{
				throw std::runtime_error(std::format("line {}: {}", 1 + std::ranges::count(_text.substr(0, _at), '\n'), what));
			}

			/// Past spaces and comments; 0 at the end
			char Next()
			{
				while (_at < _text.size())
				{
					const auto rest = _text.substr(_at);
					if (std::string_view(" \t\r\n").contains(rest[0]))
						_at++;
					else if (rest.starts_with("//"))
						_at += std::min(rest.find('\n'), rest.size());
					else if (rest.starts_with("/*"))
					{
						const auto end = rest.find("*/", 2);
						if (end == rest.npos)
							Fail("a comment does not end");
						_at += end + 2;
					}
					else
						return rest[0];
				}
				return '\0';
			}

			void Expect(char c)
			{
				if (Next() != c)
					Fail(std::format("a {} is missing", c));
				_at++;
			}

			/// Calls for each entry up to the closing bracket, which can come after a comma
			template <class F>
			void List(char open, char close, F&& entry)
			{
				Expect(open);
				while (Next() != close)
				{
					entry();
					if (Next() != close)
						Expect(',');
				}
				_at++;
			}

			/// Calls with each key, quoted, where its value starts
			template <class F>
			void Object(F&& entry)
			{
				List('{', '}', [&]
				{
					const auto key = Text();
					Expect(':');
					entry(key);
				});
			}

			std::string Text()
			{
				if (Next() != '"')
					Fail("a text in quotation marks is missing");
				const auto start = _at++;
				while (_at < _text.size() && _text[_at] != '"' && _text[_at] != '\n')
					_at += _text[_at] == '\\' ? 2 : 1;
				if (_at >= _text.size() || _text[_at] != '"')
				{
					_at = start;
					Fail("a text does not end");
				}
				_at++;
				return std::string(_text.substr(start, _at - start));
			}

			/// A value without comments and spaces
			std::string Value()
			{
				std::string out;
				const auto part = [&](std::string_view before) { out += out.size() > 1 ? "," : ""; out += before; };
				switch (Next())
				{
				case '"':
					return Text();
				case '{':
					out = "{";
					Object([&](const std::string& key) { part(key + ":"); out += Value(); });
					return out + "}";
				case '[':
					out = "[";
					List('[', ']', [&] { part(""); out += Value(); });
					return out + "]";
				default:
					const auto rest = _text.substr(_at);
					const auto word = rest.substr(0, rest.find_first_not_of("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789+-."));
					double number;
					const auto [end, error] = std::from_chars(word.data(), word.data() + word.size(), number);
					const bool numeric = !word.empty() && (word[0] == '-' || (word[0] >= '0' && word[0] <= '9')) && error == std::errc() && end == word.data() + word.size();
					if (!numeric && word != "true" && word != "false" && word != "null")
						Fail("a value is missing or not JSON");
					_at += word.size();
					return std::string(word);
				}
			}

			std::string_view _text;
			std::size_t _at = 0;
		};
	}

	Settings ParseSettings(std::string_view text)
	{
		return Parser(text).File();
	}
}
