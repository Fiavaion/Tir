// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#pragma once

#include "CoreMinimal.h"
#include "Kismet/BlueprintFunctionLibrary.h"
#include "TirBridgeLibrary.generated.h"

class AActor;
class UMaterialInterface;
class UPrimitiveComponent;
class UTirSetup;

/**
 * The plugin's bridge steps for Blueprint and Python (unreal.TirBridgeLibrary), so a headless test or an editor
 * script can run exactly what the watcher runs on each tick. Results are the JSON written to ack.json / pull-ack.json.
 */
UCLASS()
class TIRBRIDGE_API UTirBridgeLibrary : public UBlueprintFunctionLibrary
{
	GENERATED_BODY()

public:
	/** Import the push in a layer folder (as the watcher does); the ack as JSON, or "" when there was nothing new. */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static FString ProcessPush(const FString& LayerFolder, bool bForce);

	/** Answer the pull request in a layer folder; the pull ack as JSON, or "" when there was nothing new. */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static FString ProcessPull(const FString& LayerFolder, bool bForce);

	/** The bridge root the plugin watches. */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static FString GetBridgeRoot();

	/**
	 * Tír's foliage in the level, for checks: {"layers": {"<actor label>": {"instances": n, "components": n,
	 * "skinned": n, "meshes": {"<mesh path>": n}}}}, counting the instanced static and skinned mesh instances on each
	 * Tír foliage layer actor.
	 */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static FString FoliageStatus();

	/**
	 * The world transforms of the instances on an instanced static or skinned mesh component, for checks (Python
	 * cannot read a skinned component's instances itself: its instance ids do not survive the conversion).
	 */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static TArray<FTransform> FoliageInstanceTransforms(UPrimitiveComponent* Component);

	/** Place Tír's foliage again from its points and the current slots in /Game/Tir/TirSetup; layers placed. */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static int32 RebuildFoliage();

	/** What the Tír tab's Pull to Tír button does: export the landscape for Tír now; the pull ack as JSON. */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static FString PullNow();

	/** What the Tír tab's Use Python bridge instead box does (true hands the folder to tir_bridge.py). */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static void SetUsePythonBridge(bool bUsePython);

	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static bool UsesPythonBridge();

	/** A spline name as the T3D import gets it (the C++ port of tir_import.t3d_text), for checks. */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static FString SplineT3dText(const FString& Name);

	/**
	 * Add a flat landscape with edit layers to the editor level, laid out as a push's sidecar says (ue.layout:
	 * components per side, sections per component, quads per section), so the push lands at its own resolution
	 * instead of a smaller landscape's. A push with Fit then places and scales it. The new actor's name, or "" when
	 * the layout is not one Unreal offers or there is no editor level.
	 */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static FString CreateLandscape(int32 ComponentsPerSide, int32 SectionsPerComponent, int32 QuadsPerSection);

	/** The project's Tír set-up, /Game/Tir/TirSetup: created (and saved) when missing and `bCreate`, else null. */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static UTirSetup* GetSetup(bool bCreate);

	/**
	 * Put a surface material in the project set-up's slot for a Tír material layer (null empties it), as a guess or
	 * checked (checked marks it decided), and save the set-up. The next push takes that layer's textures from a checked slot. False without an
	 * editor or with a layer name that is not a plain name.
	 */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static bool SetMaterialSlot(const FString& Layer, UMaterialInterface* Material, bool bGuess);

	/**
	 * The material a landscape's layer takes its textures from: the slot in the landscape's own set-up (its
	 * TirSetup=<path> tag), else the project's; null when neither is set. `bGuess` says whether it is a guess.
	 */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static UMaterialInterface* ResolveMaterialSlot(AActor* Landscape, const FString& Layer, bool& bGuess);

	/**
	 * What the Tír tab's Search folders button does: guess the project set-up's empty or guessed slots from its search
	 * folders and save it. {"changed": ["Grass", "kind conifer", ...], "log": [...]}.
	 */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static FString SearchSetupFolders();

	/**
	 * The project settings Megaplants trees need, as the project's Config/DefaultEngine.ini has them: {"ok", "needed"
	 * (a skinned asset is in the project's set-up), "nanite_foliage", "dx12", "dx12_by_default" (DefaultGraphicsRHI_Default
	 * or no line: DirectX 12 on Windows 10 and later), "sm6", "nanite_foliage_running", "file"}.
	 */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static FString CheckProjectSettings();

	/**
	 * What the tab's Fix button does: write what is missing into DefaultEngine.ini. {"ok", "changed": [lines],
	 * "restart": true when anything changed (an editor restart is needed), "error"}.
	 */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static FString FixProjectSettings();

	/**
	 * What the tab's Apply to level button does: the landscape material built again from the current slots and the last
	 * push, and the foliage placed again, without a push. {"ok", "landscapes", "foliage", "foliage_empty", "warnings",
	 * "message"}.
	 */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static FString ApplyToLevel();

	/** What the tab's Use a separate set-up for this landscape button does; the set-up's path, or "" (see the log). */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static FString UseSeparateSetup(AActor* Landscape);

	/**
	 * What the set-up window's Use these button does, for `Landscape` (null: the selected or only one). `ChoicesJson`:
	 * [{"layer", "material": true|false, "kind", "choices": [asset paths], "leave_empty": true|false}, ...]. Every listed
	 * layer is decided unless its slot was decided meanwhile. {"ok", "skipped", "landscapes", "foliage", "foliage_empty",
	 * "warnings", "message"}; "" for JSON that is not such a list.
	 */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static FString UseSetupChoices(AActor* Landscape, const FString& ChoicesJson);

	/** True while the plugin polls the bridge folder itself. */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static bool IsWatching();
};
