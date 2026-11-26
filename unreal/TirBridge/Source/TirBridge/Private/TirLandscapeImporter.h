// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
//
// One push onto a landscape, and one pull from it: the C++ port of tir_import.do_import and
// tir_bridge.export_landscape. The height goes onto a LandscapeTexturePatch on its own edit layer, the paint
// layers become weight patches on the same patch, and the assets live under /Game/Tir exactly where the Python
// bridge puts them. The landscape material (TirMaterials) and drawn paths (TirSplines) are C++ ports of
// tir_import.py with the same assets and names; foliage becomes instanced meshes (TirFoliageImporter).
#pragma once

#include "CoreMinimal.h"
#include "Dom/JsonObject.h"
#include "TirBridgeProtocol.h"

class ALandscape;

namespace TirBridge
{
	/** What do_import returns. */
	struct FImportResult
	{
		bool bOk = false;
		FString Message;
		TArray<FString> Warnings;
		TArray<FString> Layers;
		TArray<FString> PaintLayers;
		TArray<FString> Splines;
		/** Foliage layers placed (empty without a foliage bundle). */
		TArray<FString> Foliage;
		/** Foliage layers left out because no meshes are chosen for them (or only guesses). */
		TArray<FString> FoliageEmpty;
		/** Each foliage layer's kind (conifer, rocks, ...), by layer name. */
		TMap<FString, FString> FoliageKinds;
		/** The layers of the push's landscape material (its ue.material spec), for the set-up window. */
		TArray<FString> MaterialLayers;
		FString Landscape;
		/** The push's "Size in Unreal" (1 at real size), for the landscape's size tags. */
		double SizeInUnreal = 1.0;
	};

	struct FImportOptions
	{
		FString Sidecar;
		/** The layer folder (it holds tir_import.py for the material and spline steps). */
		FString LayerFolder;
		bool bFit = false;
		/** The manifest's `landscape`, or empty. */
		FString LandscapeName;
		bool bSaveAssets = true;
		/** The push's foliage.json (already checked to be inside the layer folder), or empty. */
		FString FoliageManifest;
	};

	FImportResult ImportPush(const FImportOptions& Options, FRunLog& Log);

	/**
	 * The landscape for a push or pull (tir_import.select_landscape): the one named (actor name or label), else the
	 * level's only one, else the first with a warning. Null with OutError when there is none or none by that name.
	 */
	ALandscape* SelectLandscape(const FString& Name, TArray<FString>& OutWarnings, FString& OutError, FRunLog& Log);

	/** Replace the landscape's size tags with `SizeInUnreal` and its scale now (tir_bridge.record_size_in_unreal). */
	void RecordSizeInUnreal(ALandscape* Land, double SizeInUnreal);

	/** Answer a pull request (tir_bridge.export_landscape): files into <Folder>/pull/, the pull-ack object back. */
	TSharedRef<FJsonObject> ExportLandscape(const FString& Folder, const TSharedRef<FJsonObject>& Request, FRunLog& Log);

	/** Edit layer names of the landscape, bottom to top. */
	TArray<FString> EditLayerNames(const ALandscape* Land);
}
