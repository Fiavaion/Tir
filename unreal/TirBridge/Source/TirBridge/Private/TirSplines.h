// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
//
// Drawn paths as Landscape Splines: C++ port of tir_import.py's apply_splines and everything under it (parse_paths,
// t3d_text, spline_actor_name, spline_actor_t3d, splines_t3d, is_tir_spline, remove_tir_splines, finish_spline,
// import_splines, spline_mesh). Same T3D level import, tags (TirPath, TirPathId:<id>, TirPathActor:<name>), labels
// and meshes, so splines made by either bridge are replaced by the other.
#pragma once

#include "CoreMinimal.h"
#include "Dom/JsonObject.h"
#include "TirEditorUtil.h"

class ALandscape;

namespace TirBridge
{
	/**
	 * Replace Tír's Landscape Splines with the push's paths (a push without paths removes them); the student's own
	 * splines and copies of Tír's stay. `Ue` is the sidecar's `ue` block as sent (paths at real size, spline_meshes);
	 * `SizeInUnreal` the push's "Size in Unreal" (tir_import.world_meta's ue.size_in_unreal, 1 at real size), applied
	 * to positions, heights, widths and falloffs. `PushFolder` is where the temporary T3D file is written. Returns the
	 * names made (as the student typed them); appends warnings.
	 */
	TArray<FString> ApplySplines(ALandscape* Land, const TSharedPtr<FJsonObject>& Ue, double SizeInUnreal, const FString& PushFolder,
		TArray<FString>& OutWarnings, FRunLog& Log);

	/** tir_import.t3d_text: a spline name made safe for T3D text (accents off, ASCII letters, digits, spaces, hyphens). */
	FString SplineT3dText(const FString& Name);
}
