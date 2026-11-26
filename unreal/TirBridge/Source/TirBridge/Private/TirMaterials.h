// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
//
// The landscape material for a push: C++ port of tir_import.py's choose_material and everything under it
// (ensure_material, parse_material, material_sig, import_material_texture, build_base_material,
// set_student_params, instance_name, adopt_old_instance, ensure_landscape_material). Same asset paths, names,
// parameter names, metadata tags and graph, so a project can switch between the plugin and the Python bridge.
#pragma once

#include "CoreMinimal.h"
#include "Dom/JsonObject.h"
#include "TirEditorUtil.h"

class ALandscape;
class UMaterialInterface;

namespace TirBridge
{
	/**
	 * The material the landscape should carry, and warnings (tir_import.choose_material). `Ue` is the sidecar's `ue`
	 * block (its optional `material` is the textured material spec); `Layers` the push's paint layers; `PushFolder`
	 * the folder the material's texture files sit in. A student's own material is kept (with a warning); without a
	 * material spec the simple colour material /Game/Tir/M_TirLayers; with one, MI_Tir_<label>_<hash> of
	 * M_TirLandscape_<sig>. Never null unless the landscape has no material and building the simple one failed.
	 */
	UMaterialInterface* ChooseLandscapeMaterial(ALandscape* Land, const TSharedPtr<FJsonObject>& Ue, const TArray<FPushLayer>& Layers,
		const FString& PushFolder, bool bSaveAssets, TArray<FString>& OutWarnings, FRunLog& Log);

	/** /Game/Tir/M_TirLayers, created on first use (tir_import.ensure_material). */
	UMaterialInterface* EnsureSimpleMaterial(bool bSaveAssets, FRunLog& Log);

	/**
	 * Apply to level: build the landscape's textured Tír material again from the current set-up slots and the last
	 * push's material spec and folder (kept on its instance as the TirLastPush metadata tag), and put it on the
	 * landscape. The push folder may be pruned meanwhile: a texture whose file is gone comes from its asset imported by
	 * that push (/Game/Tir/Materials/Textures/T_<stem>_<role>), and a layer with a slot material needs neither. False
	 * with OutError when the landscape has no textured Tír material, no push is recorded on it, or a texture is neither
	 * in the folder nor imported.
	 */
	bool ReapplyLandscapeMaterial(ALandscape* Land, bool bSaveAssets, TArray<FString>& OutWarnings, FRunLog& Log, FString& OutError);
}
