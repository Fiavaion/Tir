// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#pragma once

#include "CoreMinimal.h"

namespace TirBridge
{
	/** True when the editor's Python plugin is loaded and initialised. */
	bool PythonReady();

	/** Run one Python statement; false when Python is off or the statement raised. */
	bool RunPython(const FString& Statement);

	/** A Python string literal for `Text`. */
	FString PyQuote(const FString& Text);
}
