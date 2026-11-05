// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#pragma once

#include "CoreMinimal.h"
#include "Dom/JsonObject.h"

namespace TirBridge
{
	/** True when the editor's Python plugin is loaded and initialised. */
	bool PythonReady();

	/**
	 * Call tir_plugin_glue.<Function>(out_path, *Args, save_assets) (Content/Python/tir_plugin_glue.py) and read
	 * back the JSON it wrote. False with OutError when Python is off or the call failed before writing a result.
	 */
	bool CallGlue(const FString& Function, const TArray<FString>& Args, bool bSaveAssets, TSharedPtr<FJsonObject>& OutResult,
		FString& OutError);

	/** Run one Python statement; false when Python is off or the statement raised. */
	bool RunPython(const FString& Statement);

	/** A Python string literal for `Text`. */
	FString PyQuote(const FString& Text);
}
