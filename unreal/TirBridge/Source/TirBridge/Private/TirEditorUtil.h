// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
//
// Small editor helpers shared by the push steps (height, paint layers, material, splines, foliage).
#pragma once

#include "CoreMinimal.h"
#include "TirBridgeProtocol.h"

class ALandscape;
class UTexture2D;
class UWorld;

namespace TirBridge
{
	/** One entry of the sidecar's ue.layers (a paint layer). */
	struct FPushLayer
	{
		FString Name;
		FString File;
		bool bWeightBlend = true;
	};

	/** tir_import.MIN_SCALE / MAX_SCALE: the "Size in Unreal" factors Tír sends, with float32 rounding allowed. */
	constexpr double MinScale = 0.01 * (1.0 - 1e-6);
	constexpr double MaxScale = 10.0 * (1.0 + 1e-6);

	UWorld* EditorWorld();

	/** Wait for textures, materials and other assets still compiling (tir_import.finish_compiling). */
	void FinishCompiling();

	/** Save an asset Tír made, when `bSave` (only assets under /Game/Tir/ are ever saved). */
	void SaveTirAsset(UObject* Asset, bool bSave, FRunLog& Log);

	/** Where the landscape's vertices start (cm): the bounds corner, not the actor location. */
	FVector2D TerrainCorner(const ALandscape* Land);

	/** Python's repr() of a list of text, for log lines and messages that quote one. */
	FString PyList(const TArray<FString>& Items);

	/** Python's json.dumps of a number (float repr) or of three numbers ("[1.0, 0.5, 0.25]"). */
	FString JsonNumber(double Value);
	FString JsonNumbers(const TArray<double>& Values);

	/** The first 2*Bytes hex digits of the SHA-1 of `Text` (UTF-8), as Python's hashlib.sha1(...).hexdigest()[:n]. */
	FString Sha1Hex(const FString& Text, int32 Digits);

	/** tir_import._label: the actor label with anything but ASCII letters and digits as "_", at most 40 characters. */
	FString LandscapeLabel(const ALandscape* Land);

	/**
	 * <label>_<6 hex of the SHA-1 of the actor's path>: what Tír's assets of one landscape are named by (MI_Tir_<key>,
	 * the foliage points and actors), so two landscapes with the same label, or in two levels, keep their own.
	 */
	FString LandscapeKey(const ALandscape* Land);

	/**
	 * Import `File` as a texture asset `<Dir>/<Name>` (replacing an existing one when `bReplace`), or null with
	 * OutError. Settings are the caller's.
	 */
	UTexture2D* ImportTexture(const FString& File, const FString& Dir, const FString& Name, bool bReplace, FString& OutError);
}
