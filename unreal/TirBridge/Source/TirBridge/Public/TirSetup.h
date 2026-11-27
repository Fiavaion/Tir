// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
//
// The project's choices of the materials and meshes Tír's layers are drawn with: /Game/Tir/TirSetup, a data asset
// the student fills in with their own (Fab, Megascans, Megaplants) assets. A landscape tagged TirSetup=<asset path>
// uses that asset first, and any slot left empty there falls through to the project's.
#pragma once

#include "CoreMinimal.h"
#include "Engine/DataAsset.h"
#include "TirSetup.generated.h"

class AActor;
class UMaterialInterface;

namespace TirBridge
{
	struct FRunLog;
}

/** The surface material a Tír material layer takes its textures from. */
USTRUCT(BlueprintType)
struct TIRBRIDGE_API FTirMaterialSlot
{
	GENERATED_BODY()

	/** A material or material instance (a Fab or Megascans surface): its colour, normal, roughness and height maps. */
	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Material")
	TSoftObjectPtr<UMaterialInterface> Material;

	/** Found by a folder search and not yet confirmed: Tír's own textures are used until this is unticked. */
	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Material", meta = (DisplayName = "Guess (untick when right)"))
	bool bGuess = false;

	/**
	 * Chosen in the set-up window or the Tír tab, empty or not: an empty decided slot means "use Tír's textures", and
	 * a push does not ask about it again.
	 */
	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Material", meta = (DisplayName = "Decided"))
	bool bDecided = false;

	/** Set: a material is chosen, guessed or not. */
	bool IsSet() const { return !Material.IsNull(); }

	/** Decided, or a material set and not a guess (slots from before the Decided mark). */
	bool IsDecided() const { return bDecided || (IsSet() && !bGuess); }

	/** A push asks about this layer: the slot is undecided, or a guess. */
	bool NeedsChoice() const { return !IsDecided() || bGuess; }
};

/** One mesh a foliage layer may place, and how often relative to the layer's other meshes. */
USTRUCT(BlueprintType)
struct TIRBRIDGE_API FTirFoliageMesh
{
	GENERATED_BODY()

	/** A static mesh, or a skinned asset (a Megaplants tree). */
	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Foliage", meta = (AllowedClasses = "/Script/Engine.StaticMesh,/Script/Engine.SkinnedAsset"))
	TSoftObjectPtr<UObject> Mesh;

	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Foliage", meta = (ClampMin = "1"))
	int32 Weight = 1;
};

/** The meshes for a foliage layer (or a kind of layer) and how they sit on the ground. */
USTRUCT(BlueprintType)
struct TIRBRIDGE_API FTirFoliageSlot
{
	GENERATED_BODY()

	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Foliage")
	TArray<FTirFoliageMesh> Meshes;

	/** Found by a folder search and not yet confirmed: the layer is left out until this is unticked. */
	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Foliage", meta = (DisplayName = "Guess (untick when right)"))
	bool bGuess = false;

	/**
	 * Chosen in the set-up window or the Tír tab, empty or not: an empty decided slot means "leave this layer out", and
	 * a push does not ask about it again.
	 */
	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Foliage", meta = (DisplayName = "Decided"))
	bool bDecided = false;

	/** Largest horizontal size in metres, picked between X and Y per instance; 0 keeps each mesh's own size. */
	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Foliage", meta = (ClampMin = "0"))
	FVector2D SizeM = FVector2D::ZeroVector;

	/** How far each instance sinks into the ground, in metres. */
	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Foliage", meta = (ClampMin = "0"))
	float SinkM = 0.05f;

	/** How far each instance sinks into the ground, as a share of the mesh's height. */
	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Foliage", meta = (ClampMin = "0", ClampMax = "1"))
	float SinkFraction = 0.f;

	/** Each instance leans up to this many degrees, picked per instance. */
	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Foliage", meta = (ClampMin = "0", ClampMax = "45"))
	float TiltDeg = 0.f;

	/** Set: at least one mesh is chosen, guessed or not. */
	bool IsSet() const;

	/** Decided, or meshes set and not a guess (slots from before the Decided mark). */
	bool IsDecided() const { return bDecided || (IsSet() && !bGuess); }

	/** A push asks about this layer: the slot is undecided, or a guess. */
	bool NeedsChoice() const { return !IsDecided() || bGuess; }

	/** A slot with no meshes and the ground settings of a layer kind (rocks, conifer, broadleaf, other kinds). */
	static FTirFoliageSlot ForKind(const FString& Kind);
};

/**
 * Tír's set-up for this project: /Game/Tir/TirSetup, created on first use. Materials maps a Tír material layer (Grass,
 * Rock, Snow, ...) to the surface material it takes its textures from; Layers maps a Tír foliage layer name, and Kinds
 * a layer kind (conifer, broadleaf, shrubs, grass, flowers, rocks, custom), to meshes. A layer name wins over its
 * kind. A slot is decided once it is chosen in the set-up window or the Tír tab (an empty decided slot: Tír's own
 * textures, or the layer left out); a push asks only about layers whose slot is undecided or a guess, and the folder
 * search never changes a decided slot that is not a guess.
 */
UCLASS(BlueprintType)
class TIRBRIDGE_API UTirSetup : public UDataAsset
{
	GENERATED_BODY()

public:
	UTirSetup();

	/** Where a folder search looks for surfaces and meshes. */
	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Search")
	TArray<FString> SearchFolders;

	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Materials")
	TMap<FString, FTirMaterialSlot> Materials;

	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Foliage")
	TMap<FString, FTirFoliageSlot> Layers;

	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Foliage")
	TMap<FString, FTirFoliageSlot> Kinds;

	/** /Game/Tir/TirSetup. */
	static const TCHAR* ProjectPath;
	/** The landscape tag naming a per-landscape set-up: "TirSetup=<asset path>". */
	static const TCHAR* OverrideTag;

	/** The project's set-up, or null when there is none yet. */
	static UTirSetup* FindProject();

	/**
	 * The project's set-up, created when missing (with the meshes of an older /Game/Tir/Foliage/TirFoliageLayers
	 * copied in, Tír's placeholder meshes left out), and saved when `bSave`.
	 */
	static UTirSetup* EnsureProject(bool bSave, TirBridge::FRunLog& Log);

	/** The set-up a landscape's TirSetup=<path> tag names, or null. */
	static UTirSetup* FindOverride(const AActor* Landscape);

	/**
	 * The material slot for a layer: the landscape's own set-up's when it is set or decided there, else the project's.
	 * Empty when neither has one (an empty decided slot is returned as it is: Tír's textures, chosen).
	 */
	static FTirMaterialSlot ResolveMaterial(const AActor* Landscape, const FString& Layer);

	/**
	 * The foliage slot for a layer: by layer name (the landscape's set-up, then the project's), then by kind (the
	 * same order), the first that is set or decided (an empty decided slot: the layer is left out, chosen). False with
	 * ForKind(Kind) when none is.
	 */
	static bool ResolveFoliage(const AActor* Landscape, const FString& Layer, const FString& Kind, FTirFoliageSlot& Out);

	/** Copy the entries of the old TirFoliageLayers asset that are not Tír placeholders; how many were copied. */
	int32 MigrateFoliageLayers();

	/** Any material, layer or kind slot holds a material or a mesh (a guess counts) or is decided. */
	bool HasAnySlotSet() const;

	/** Any mesh in the set-up's foliage slots is a skinned asset (a Megaplants tree), guessed or not. */
	bool HasSkinnedAsset() const;

	/**
	 * The folder search: the material instances and meshes in SearchFolders (the Asset Registry, Tír's own /Game/Tir
	 * left out), matched by the words of their name and folder path, go into the Grass, Rock and Snow material slots
	 * and the rocks, conifer, broadleaf, shrubs and grass kind slots as guesses (bGuess), sorted by path, at most eight
	 * meshes a slot, weight 1. A slot that is decided (or set) and not a guess is never touched. The slots written, as "Grass" or
	 * "kind conifer"; the caller saves.
	 */
	TArray<FString> SearchFolderGuesses(TirBridge::FRunLog& Log);

	/** The set-up the Tír tab and the window edit for a landscape: its own (TirSetup= tag), else the project's (made when missing). */
	static UTirSetup* Active(const AActor* Landscape, bool bSave, TirBridge::FRunLog& Log);

	/** Save a set-up after a change, when the plugin's settings save Tír's assets. */
	static void SaveSetup(UTirSetup* Setup, TirBridge::FRunLog& Log);

#if WITH_EDITOR
	/** Keeps the slots as they were, so PostEditChangeProperty can tell which one the details view changed. */
	virtual void PreEditChange(FProperty* PropertyAboutToChange) override;

	/**
	 * A slot changed in the details view (the Tír tab) is marked decided, unless the edit was to its Decided box; a kind
	 * slot added there starts from that kind's ground settings (FTirFoliageSlot::ForKind).
	 */
	virtual void PostEditChangeProperty(FPropertyChangedEvent& Event) override;

private:
	TMap<FString, FTirMaterialSlot> MaterialsBeforeEdit;
	TMap<FString, FTirFoliageSlot> LayersBeforeEdit;
	TMap<FString, FTirFoliageSlot> KindsBeforeEdit;
	bool bHaveBeforeEdit = false;
#endif
};

/** What the project's Config/DefaultEngine.ini says about the settings Megaplants trees (skinned assets) need. */
struct TIRBRIDGE_API FTirProjectSettingsStatus
{
	/** [/Script/Engine.RendererSettings] r.Nanite.Foliage=True. */
	bool bNaniteFoliage = false;
	/**
	 * [/Script/WindowsTargetPlatform.WindowsTargetSettings] DefaultGraphicsRHI=DefaultGraphicsRHI_DX12, or
	 * DefaultGraphicsRHI_Default (which is DirectX 12 on Windows 10 and later; bDx12ByDefault).
	 */
	bool bDx12 = false;
	/** DirectX 12 through DefaultGraphicsRHI_Default (or no DefaultGraphicsRHI line, the engine's default). */
	bool bDx12ByDefault = false;
	/** The same section's D3D12TargetedShaderFormats holds PCD3D_SM6. */
	bool bSm6 = false;
	/** The editor running now has Nanite foliage on (it reads the file at start, so a Fix shows after a restart). */
	bool bNaniteFoliageRunning = false;
	FString File;

	bool IsOk() const { return bNaniteFoliage && bDx12 && bSm6; }

	/** Read the project's DefaultEngine.ini (and the running console variable). */
	static FTirProjectSettingsStatus Check();

	/**
	 * Write what is missing into the project's DefaultEngine.ini: r.Nanite.Foliage=True, DefaultGraphicsRHI_DX12,
	 * -D3D12TargetedShaderFormats=PCD3D_SM5 and +D3D12TargetedShaderFormats=PCD3D_SM6. No line is ever removed: a key
	 * is set by changing only its last plain line in the section (or adding one), and the +/- lines go after the
	 * section's existing lines, since Unreal applies them in order. The lines added or changed (empty when nothing was
	 * missing); false with OutError when the file could not be written.
	 */
	static bool Fix(TArray<FString>& OutChanged, FString& OutError);
};
