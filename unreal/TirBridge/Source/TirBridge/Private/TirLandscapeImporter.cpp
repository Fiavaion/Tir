// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#include "TirLandscapeImporter.h"

#include "AssetCompilingManager.h"
#include "AssetImportTask.h"
#include "AssetRegistry/AssetRegistryModule.h"
#include "AssetToolsModule.h"
#include "EditorAssetLibrary.h"
#include "Editor.h"
#include "Engine/Texture2D.h"
#include "Engine/TextureRenderTarget2D.h"
#include "EngineUtils.h"
#include "HAL/FileManager.h"
#include "HAL/PlatformProcess.h"
#include "IAssetTools.h"
#include "Kismet/KismetRenderingLibrary.h"
#include "Landscape.h"
#include "LandscapeEditLayer.h"
#include "LandscapeEditTypes.h"
#include "LandscapeLayerInfoObject.h"
#include "LandscapeSettings.h"
#include "LandscapeTexturePatch.h"
#include "Materials/MaterialInterface.h"
#include "Misc/FileHelper.h"
#include "Misc/Paths.h"
#include "Subsystems/EditorActorSubsystem.h"
#include "Subsystems/UnrealEditorSubsystem.h"
#include "TextureResource.h"
#include "TirPython.h"
#include "UObject/Package.h"

namespace TirBridge
{
	// Asset locations shared with tir_import.py: the plugin and the Python bridge must find each other's assets.
	static const TCHAR* PatchLabel = TEXT("TirPatch");
	static const TCHAR* LayerDir = TEXT("/Game/Tir/Layers");
	static const TCHAR* PatchTexDir = TEXT("/Game/Tir/Patches");
	static const TCHAR* SizeTag = TEXT("TirSizeInUnreal=");
	static const TCHAR* ScaleTag = TEXT("TirScaleAtPush=");
	// tir_import.MIN_SCALE / MAX_SCALE: the "Size in Unreal" factors Tír sends, with float32 rounding allowed.
	static constexpr double MinScale = 0.01 * (1.0 - 1e-6);
	static constexpr double MaxScale = 10.0 * (1.0 + 1e-6);
	// How long a push waits for one patch texture to build before going ahead with a warning.
	static constexpr double TextureWaitSeconds = 120.0;
	static constexpr int32 ExportAttempts = 4;
	static constexpr int32 ExportGrid = 17;

	static const TCHAR* RescaledWarning = TEXT("The landscape was rescaled in Unreal after sending, so Tír's height patch no longer "
		"lines up with it; send again from Tír to fix it.");

	/** Python's repr() of a list of text, for log lines and messages that quote one. */
	static FString PyList(const TArray<FString>& Items)
	{
		TArray<FString> Quoted;
		for (const FString& Item : Items)
		{
			Quoted.Add(TEXT("'") + Item + TEXT("'"));
		}
		return TEXT("[") + FString::Join(Quoted, TEXT(", ")) + TEXT("]");
	}

	static UWorld* EditorWorld()
	{
		return GEditor ? GEditor->GetEditorWorldContext().World() : nullptr;
	}

	static void FinishCompiling()
	{
		FAssetCompilingManager::Get().FinishAllCompilation();
	}

	static void SaveAsset(UObject* Asset, bool bSave, FRunLog& Log)
	{
		if (!bSave || !Asset)
		{
			return;
		}
		// Only Tír's own assets under /Game/Tir are ever saved here.
		if (!Asset->GetPathName().StartsWith(TEXT("/Game/Tir/")) || !UEditorAssetLibrary::SaveLoadedAsset(Asset, false))
		{
			Log.Add(FString::Printf(TEXT("STEP FAILED: save %s"), *Asset->GetPathName()));
		}
	}

	// ------------------------------------------------------------------------------------------- the sidecar

	struct FPushLayer
	{
		FString Name;
		FString File;
		bool bWeightBlend = true;
	};

	/** The sidecar as Unreal builds it (tir_import.world_meta): a push at "Size in Unreal" s scaled by s. */
	struct FMeta
	{
		double SizeM[2] = {0, 0};
		double HeightMinM = 0;
		double HeightMaxM = 0;
		double ZScale = 1;
		double LocationZcm = 0;
		int32 Vertices = 0;
		FString EditLayer;
		TArray<FPushLayer> Layers;
		bool bHasSizeInUnreal = false;
		double SizeInUnreal = 1.0;
	};

	static bool Number(const TSharedPtr<FJsonValue>& V, const FString& What, double& Out, FString& Error)
	{
		if (!V.IsValid() || V->Type != EJson::Number || !FMath::IsFinite(V->AsNumber()))
		{
			Error = FString::Printf(TEXT("%s must be a finite number"), *What);
			return false;
		}
		Out = V->AsNumber();
		return true;
	}

	static bool ParseMeta(const TSharedRef<FJsonObject>& Root, FMeta& M, FString& Error)
	{
		const TSharedPtr<FJsonObject>* Ue = nullptr;
		const TSharedPtr<FJsonObject>* Extent = nullptr;
		if (!Root->TryGetObjectField(TEXT("ue"), Ue) || !Root->TryGetObjectField(TEXT("extent"), Extent))
		{
			Error = TEXT("the sidecar has no ue or extent block");
			return false;
		}
		double S = 1.0;
		if (TSharedPtr<FJsonValue> Scale = (*Ue)->TryGetField(TEXT("scale")))
		{
			if (!Number(Scale, TEXT("ue.scale"), S, Error))
			{
				return false;
			}
			if (S < MinScale || S > MaxScale)
			{
				Error = FString::Printf(TEXT("ue.scale = %s is out of range"), *PyG(S));
				return false;
			}
		}
		const TArray<TSharedPtr<FJsonValue>>* Size = nullptr;
		if (!(*Extent)->TryGetArrayField(TEXT("size_m"), Size) || Size->Num() != 2)
		{
			Error = TEXT("extent.size_m must be two numbers");
			return false;
		}
		bool bOk = Number((*Size)[0], TEXT("extent.size_m"), M.SizeM[0], Error) && Number((*Size)[1], TEXT("extent.size_m"), M.SizeM[1], Error)
			&& Number(Root->TryGetField(TEXT("height_min_m")), TEXT("height_min_m"), M.HeightMinM, Error)
			&& Number(Root->TryGetField(TEXT("height_max_m")), TEXT("height_max_m"), M.HeightMaxM, Error)
			&& Number((*Ue)->TryGetField(TEXT("z_scale")), TEXT("ue.z_scale"), M.ZScale, Error)
			&& Number((*Ue)->TryGetField(TEXT("location_z_cm")), TEXT("ue.location_z_cm"), M.LocationZcm, Error);
		if (!bOk)
		{
			return false;
		}
		const TSharedPtr<FJsonObject>* Layout = nullptr;
		double Vertices = 0;
		if (!(*Ue)->TryGetObjectField(TEXT("layout"), Layout) || !Number((*Layout)->TryGetField(TEXT("vertices")), TEXT("ue.layout.vertices"), Vertices, Error))
		{
			Error = Error.IsEmpty() ? TEXT("ue.layout.vertices is missing") : Error;
			return false;
		}
		M.Vertices = static_cast<int32>(Vertices);
		(*Ue)->TryGetStringField(TEXT("edit_layer"), M.EditLayer);
		const TArray<TSharedPtr<FJsonValue>>* Layers = nullptr;
		if ((*Ue)->TryGetArrayField(TEXT("layers"), Layers))
		{
			for (const TSharedPtr<FJsonValue>& L : *Layers)
			{
				const TSharedPtr<FJsonObject>* LO = nullptr;
				if (!L.IsValid() || !L->TryGetObject(LO))
				{
					continue;
				}
				FPushLayer P;
				(*LO)->TryGetStringField(TEXT("name"), P.Name);
				(*LO)->TryGetStringField(TEXT("file"), P.File);
				bool bBlend = true;
				if ((*LO)->TryGetBoolField(TEXT("weight_blend"), bBlend))
				{
					P.bWeightBlend = bBlend;
				}
				M.Layers.Add(P);
			}
		}
		if (S != 1.0)
		{
			M.SizeM[0] *= S;
			M.SizeM[1] *= S;
			M.HeightMinM *= S;
			M.HeightMaxM *= S;
			M.ZScale *= S;
			M.LocationZcm *= S;
			M.bHasSizeInUnreal = true;
			M.SizeInUnreal = S;
		}
		return true;
	}

	// ------------------------------------------------------------------------------------------- landscapes

	TArray<FString> EditLayerNames(const ALandscape* Land)
	{
		TArray<FString> Names;
		if (Land)
		{
			for (const ULandscapeEditLayerBase* Layer : Land->GetEditLayersConst())
			{
				if (Layer)
				{
					Names.Add(Layer->GetName().ToString());
				}
			}
		}
		return Names;
	}

	static TArray<ALandscape*> FindLandscapes()
	{
		TArray<ALandscape*> Out;
		if (UWorld* World = EditorWorld())
		{
			for (TActorIterator<ALandscape> It(World); It; ++It)
			{
				Out.Add(*It);
			}
		}
		return Out;
	}

	ALandscape* SelectLandscape(const FString& Name, TArray<FString>& OutWarnings, FString& OutError, FRunLog& Log)
	{
		const TArray<ALandscape*> Lands = FindLandscapes();
		if (Lands.IsEmpty())
		{
			OutError = TEXT("no Landscape actor in the level; create one first (Landscape mode > Manage > New)");
			return nullptr;
		}
		TArray<FString> Names;
		for (const ALandscape* L : Lands)
		{
			Names.Add(L->GetName());
		}
		Names.Sort();
		if (!Name.IsEmpty())
		{
			for (ALandscape* L : Lands)
			{
				if (Name == L->GetName() || Name == L->GetActorLabel())
				{
					return L;
				}
			}
			OutError = FString::Printf(TEXT("no Landscape named '%s' in the level (it has: %s)"), *Name, *FString::Join(Names, TEXT(", ")));
			return nullptr;
		}
		if (Lands.Num() > 1)
		{
			OutWarnings.Add(FString::Printf(TEXT("the level has %d landscapes (%s) and the push named none, so %s was used; name one in Tir "
				"(push --landscape NAME) to choose"), Lands.Num(), *FString::Join(Names, TEXT(", ")), *Lands[0]->GetName()));
		}
		return Lands[0];
	}

	static void LandscapeQuads(const ALandscape* Land, int32& Qx, int32& Qy)
	{
		FVector Origin, Extent;
		Land->GetActorBounds(false, Origin, Extent);
		const FVector S = Land->GetActorScale3D();
		Qx = FMath::Max(1, FMath::RoundToInt32(Extent.X * 2.0 / S.X));
		Qy = FMath::Max(1, FMath::RoundToInt32(Extent.Y * 2.0 / S.Y));
	}

	/** Where the landscape's vertices start (cm): the bounds corner, not the actor location. */
	static FVector2D TerrainCorner(const ALandscape* Land)
	{
		FVector Origin, Extent;
		Land->GetActorBounds(false, Origin, Extent);
		return FVector2D(Origin.X - Extent.X, Origin.Y - Extent.Y);
	}

	static TArray<FString> FitLandscape(ALandscape* Land, const FMeta& M, FRunLog& Log)
	{
		const double Size[2] = {M.SizeM[0] * 100.0, M.SizeM[1] * 100.0};
		int32 Qx = 1, Qy = 1;
		LandscapeQuads(Land, Qx, Qy);
		const FVector Loc = Land->GetActorLocation();
		Land->SetActorTransform(FTransform(FRotator::ZeroRotator, FVector(Loc.X, Loc.Y, M.LocationZcm),
			FVector(Size[0] / Qx, Size[1] / Qy, M.ZScale)), false, nullptr, ETeleportType::None);
		Log.Add(FString::Printf(TEXT("fitted landscape (%d x %d quads) to the terrain: %s"), Qx, Qy, *Land->GetActorTransform().ToString()));
		TArray<FString> Warnings;
		const int32 Push = M.Vertices - 1;
		if (Qx != Qy)
		{
			Warnings.Add(FString::Printf(TEXT("the landscape is %d x %d vertices, not square; it was stretched to cover the "
				"terrain (cells %.1f x %.1f m)"), Qx + 1, Qy + 1, Size[0] / Qx / 100.0, Size[1] / Qy / 100.0));
		}
		if (FMath::Min(Qx, Qy) < Push)
		{
			Warnings.Add(FString::Printf(TEXT("the landscape has %d x %d vertices but the terrain was sent at %d x %d; Unreal keeps "
				"only its own vertices, so detail is lost. Make a %d x %d landscape for full detail"),
				Qx + 1, Qy + 1, Push + 1, Push + 1, Push + 1, Push + 1));
		}
		for (const FString& W : Warnings)
		{
			Log.Add(TEXT("WARNING: ") + W);
		}
		return Warnings;
	}

	static void FrameCamera(const ALandscape* Land, const FMeta& M, FRunLog& Log)
	{
		const double Size[2] = {M.SizeM[0] * 100.0, M.SizeM[1] * 100.0};
		const double Lo = M.HeightMinM * 100.0, Hi = M.HeightMaxM * 100.0;
		const FVector2D Corner = TerrainCorner(Land);
		const FVector Centre(Corner.X + Size[0] / 2.0, Corner.Y + Size[1] / 2.0, (Lo + Hi) / 2.0);
		const double D = FMath::Max(Size[0], Size[1]);
		const FVector Eye(Centre.X - D * 0.75, Centre.Y - D * 0.75, Hi + D * 0.45);
		if (UUnrealEditorSubsystem* Sub = GEditor ? GEditor->GetEditorSubsystem<UUnrealEditorSubsystem>() : nullptr)
		{
			Sub->SetLevelViewportCameraInfo(Eye, (Centre - Eye).Rotation());
			Log.Add(TEXT("framed the camera on the terrain"));
		}
	}

	static FString WarnZRange(const ALandscape* Land, const FMeta& M, FRunLog& Log)
	{
		const double Lo = M.HeightMinM, Hi = M.HeightMaxM;
		const FTransform T = Land->GetActorTransform();
		const double Z0 = T.GetTranslation().Z / 100.0;
		const double Half = 256.0 * T.GetScale3D().Z / 100.0;
		if (Lo < Z0 - Half || Hi > Z0 + Half)
		{
			const double Need = (Hi - Lo) * 100.0 / 512.0 * 1.0001;
			const FString Msg = FString::Printf(TEXT("landscape Z range %.0f..%.0f m cannot hold the terrain %.0f..%.0f m; heights will clamp. "
				"Tick 'Fit the landscape' in Tir, or set Location Z to %.0f cm and Scale Z to %.2f."),
				Z0 - Half, Z0 + Half, Lo, Hi, (Lo + Hi) / 2.0 * 100.0, Need);
			Log.Add(TEXT("WARNING: ") + Msg);
			return Msg;
		}
		return FString();
	}

	// ------------------------------------------------------------------------------------------- textures

	static FString PatchTextureDir(const FMeta& M)
	{
		return FString::Printf(TEXT("%s/%s"), PatchTexDir, LayerNameOk(M.EditLayer) ? *M.EditLayer : TEXT("Tir"));
	}

	/** Wait until `Tex` is built, up to `Timeout` seconds (tir_import.wait_texture_ready). */
	static bool WaitTextureReady(UTexture2D* Tex, double Timeout, FRunLog& Log)
	{
		const double Deadline = FPlatformTime::Seconds() + Timeout;
		while (true)
		{
			FinishCompiling();
			if (!Tex->IsDefaultTexture())
			{
				return true;
			}
			if (FPlatformTime::Seconds() > Deadline)
			{
				Log.Add(FString::Printf(TEXT("WARNING: %s is still building"), *Tex->GetName()));
				return false;
			}
			FPlatformProcess::Sleep(0.1f);
		}
	}

	/** Linear, grayscale, no mips: set only what differs (each change rebuilds the texture), then wait for it. */
	static void PatchTextureSettings(UTexture2D* Tex, FRunLog& Log)
	{
		bool bChanged = false;
		if (Tex->SRGB)
		{
			Tex->SRGB = false;
			bChanged = true;
		}
		if (Tex->CompressionSettings != TC_Grayscale)
		{
			Tex->CompressionSettings = TC_Grayscale;
			bChanged = true;
		}
		if (Tex->MipGenSettings != TMGS_NoMipmaps)
		{
			Tex->MipGenSettings = TMGS_NoMipmaps;
			bChanged = true;
		}
		if (bChanged)
		{
			Tex->Modify();
			Tex->PostEditChange();
		}
		WaitTextureReady(Tex, TextureWaitSeconds, Log);
	}

	/** The patch's texture as a real asset, /Game/Tir/Patches/<edit layer>/<Name>, re-imported over itself. */
	static UTexture2D* PatchTexture(const FString& Png, const FString& Name, const FMeta& M, bool bSave, FRunLog& Log, FString& Error)
	{
		UAssetImportTask* Task = NewObject<UAssetImportTask>();
		Task->Filename = Png;
		Task->DestinationPath = PatchTextureDir(M);
		Task->DestinationName = Name;
		Task->bReplaceExisting = true;
		Task->bAutomated = true;
		Task->bSave = false;
		FAssetToolsModule::GetModule().Get().ImportAssetTasks({Task});
		UTexture2D* Tex = nullptr;
		if (!Task->ImportedObjectPaths.IsEmpty())
		{
			Tex = Cast<UTexture2D>(UEditorAssetLibrary::LoadAsset(Task->ImportedObjectPaths[0]));
		}
		if (!Tex)
		{
			Error = FString::Printf(TEXT("importing %s gave no texture"), *Png);
			Log.Add(FString::Printf(TEXT("STEP FAILED: import %s: %s"), *Name, *Error));
			return nullptr;
		}
		PatchTextureSettings(Tex, Log);
		SaveAsset(Tex, bSave, Log);
		return Tex;
	}

	/** Delete weightmap textures of layers the push no longer has. */
	static void PruneWeightTextures(const FMeta& M, const TArray<FString>& Keep, FRunLog& Log)
	{
		TSet<FString> KeepNames;
		for (const FString& N : Keep)
		{
			KeepNames.Add(TEXT("Weight_") + N);
		}
		for (const FString& Path : UEditorAssetLibrary::ListAssets(PatchTextureDir(M), false, false))
		{
			FString Name = FPaths::GetBaseFilename(Path);
			Name.Split(TEXT("."), &Name, nullptr);
			if (Name.StartsWith(TEXT("Weight_")) && !KeepNames.Contains(Name) && !UEditorAssetLibrary::DeleteAsset(Path))
			{
				Log.Add(FString::Printf(TEXT("STEP FAILED: delete stale %s"), *Name));
			}
		}
	}

	// ------------------------------------------------------------------------------------------- paint layers

	/**
	 * Layer info per Tír layer (tir_import.ensure_layer_infos): the landscape's own one when it already has a target
	 * layer of that name, else /Game/Tir/Layers/LI_<name> (made here on first use; C++ can name a layer info
	 * directly, where Python goes through a T3D import).
	 */
	static bool EnsureLayerInfos(ALandscape* Land, const TArray<FPushLayer>& Layers, bool bSave, TMap<FString, ULandscapeLayerInfoObject*>& Infos,
		FRunLog& Log, FString& Error)
	{
		const TMap<FName, FLandscapeTargetLayerSettings>& Targets = Land->GetTargetLayers();
		TArray<FString> Missing;
		for (const FPushLayer& L : Layers)
		{
			const FLandscapeTargetLayerSettings* Have = Targets.Find(FName(*L.Name));
			ULandscapeLayerInfoObject* Own = Have ? Have->LayerInfoObj.Get() : nullptr;
			if (Own && Own->GetLayerName().ToString() == L.Name)
			{
				Infos.Add(L.Name, Own);
				continue;
			}
			const FString Path = FString::Printf(TEXT("%s/LI_%s"), LayerDir, *L.Name);
			if (UEditorAssetLibrary::DoesAssetExist(Path))
			{
				ULandscapeLayerInfoObject* Info = Cast<ULandscapeLayerInfoObject>(UEditorAssetLibrary::LoadAsset(Path));
				if (Info && Info->GetLayerName().ToString() == L.Name)
				{
					Infos.Add(L.Name, Info);
					continue;
				}
				Error = FString::Printf(TEXT("%s exists but its layer is named %s"), *Path, Info ? *Info->GetLayerName().ToString() : TEXT("(not a layer info)"));
				return false;
			}
			Missing.Add(L.Name);
		}
		for (const FString& N : Missing)
		{
			const FString AssetName = TEXT("LI_") + N;
			UPackage* Package = CreatePackage(*FString::Printf(TEXT("%s/%s"), LayerDir, *AssetName));
			ULandscapeLayerInfoObject* Info = NewObject<ULandscapeLayerInfoObject>(Package, *AssetName, RF_Public | RF_Standalone | RF_Transactional);
			Info->SetLayerName(FName(*N), false);
			FAssetRegistryModule::AssetCreated(Info);
			Package->MarkPackageDirty();
			Infos.Add(N, Info);
		}
		if (!Missing.IsEmpty())
		{
			TArray<FString> Sorted = Missing;
			Sorted.Sort();
			Log.Add(FString::Printf(TEXT("created layer infos %s in %s"), *PyList(Sorted), LayerDir));
		}
		for (const FPushLayer& L : Layers)
		{
			ULandscapeLayerInfoObject* Info = Infos.FindRef(L.Name);
			if (Info && Info->GetPathName().StartsWith(FString(LayerDir) + TEXT("/")))
			{
				Info->SetBlendMethod(L.bWeightBlend ? ELandscapeTargetLayerBlendMethod::FinalWeightBlending : ELandscapeTargetLayerBlendMethod::None, false);
				if (Missing.Contains(L.Name))
				{
					SaveAsset(Info, bSave, Log);
				}
			}
		}
		return true;
	}

	/**
	 * The material the landscape should carry (tir_import.choose_material, run through tir_plugin_glue.py so the
	 * material assets are the Python bridge's own). Without Python the landscape keeps its material.
	 */
	static UMaterialInterface* ChooseMaterial(ALandscape* Land, const FImportOptions& O, const FString& PushFolder, TArray<FString>& Warnings,
		FRunLog& Log)
	{
		TSharedPtr<FJsonObject> Result;
		FString Error;
		const bool bOk = CallGlue(TEXT("choose_material"), {O.LayerFolder, Land->GetPathName(), O.Sidecar, PushFolder}, O.bSaveAssets, Result, Error);
		if (Result.IsValid())
		{
			const TArray<TSharedPtr<FJsonValue>>* Lines = nullptr;
			if (Result->TryGetArrayField(TEXT("log"), Lines))
			{
				for (const TSharedPtr<FJsonValue>& L : *Lines)
				{
					FString Line = L->AsString();
					Line.RemoveFromStart(TEXT("[tir] "));
					Log.Add(TEXT("python: ") + Line);
				}
			}
		}
		if (!bOk)
		{
			UMaterialInterface* Current = Land->GetLandscapeMaterial();
			Warnings.Add(FString::Printf(TEXT("the landscape material was not set (%s); the landscape keeps %s"), *Error,
				Current ? *Current->GetName() : TEXT("no material")));
			return Current;
		}
		const TArray<TSharedPtr<FJsonValue>>* W = nullptr;
		if (Result->TryGetArrayField(TEXT("warnings"), W))
		{
			for (const TSharedPtr<FJsonValue>& V : *W)
			{
				Warnings.Add(V->AsString());
			}
		}
		FString Path;
		if (!Result->TryGetStringField(TEXT("material"), Path) || Path.IsEmpty())
		{
			return nullptr;
		}
		return LoadObject<UMaterialInterface>(nullptr, *Path);
	}

	/** Paint layers as weight patches on Tír's texture patch (tir_import.apply_layers). */
	static bool ApplyLayers(ALandscape* Land, ULandscapeTexturePatch* Comp, const FMeta& M, const FImportOptions& O, const FString& PushFolder,
		TArray<FString>& Applied, TArray<FString>& Warnings, FRunLog& Log, FString& Error)
	{
		TArray<FString> Bad;
		for (const FPushLayer& L : M.Layers)
		{
			if (!LayerNameOk(L.Name))
			{
				Bad.Add(L.Name);
			}
		}
		if (!Bad.IsEmpty())
		{
			Error = FString::Printf(TEXT("refusing layer names that are not plain names: %s"), *PyList(Bad));
			return false;
		}
		if (M.Layers.IsEmpty())
		{
			Comp->RemoveAllWeightPatches();
			PruneWeightTextures(M, {}, Log);
			return true;
		}
		TMap<FString, ULandscapeLayerInfoObject*> Infos;
		if (!EnsureLayerInfos(Land, M.Layers, O.bSaveAssets, Infos, Log, Error))
		{
			return false;
		}
		UMaterialInterface* Material = ChooseMaterial(Land, O, PushFolder, Warnings, Log);
		for (const TPair<FString, ULandscapeLayerInfoObject*>& Pair : Infos)
		{
			const FName Name(*Pair.Key);
			const FLandscapeTargetLayerSettings* Have = Land->GetTargetLayers().Find(Name);
			if (Have && Have->LayerInfoObj == Pair.Value)
			{
				continue;
			}
			const FLandscapeTargetLayerSettings Settings(Pair.Value);
			if (Have)
			{
				Land->UpdateTargetLayer(Name, Settings, false);
			}
			else
			{
				Land->AddTargetLayer(Name, Settings, false);
			}
		}
		// Setting the material runs the landscape's post-edit-change, which registers the target layers. (What
		// EditorSetLandscapeMaterial does; that function is not exported from the Landscape module.)
		Land->LandscapeMaterial = Material;
		FPropertyChangedEvent MaterialChanged(FindFieldChecked<FProperty>(ALandscapeProxy::StaticClass(), TEXT("LandscapeMaterial")));
		Land->PostEditChangeProperty(MaterialChanged);
		TArray<FString> Lost;
		for (const TPair<FString, ULandscapeLayerInfoObject*>& Pair : Infos)
		{
			if (!Land->GetTargetLayers().Contains(FName(*Pair.Key)))
			{
				Lost.Add(Pair.Key);
			}
		}
		if (!Lost.IsEmpty())
		{
			Warnings.Add(FString::Printf(TEXT("the landscape did not take target layers %s"), *FString::Join(Lost, TEXT(", "))));
		}
		Comp->RemoveAllWeightPatches();
		for (const FPushLayer& L : M.Layers)
		{
			if (Lost.Contains(L.Name))
			{
				continue;
			}
			FString File, ReadError;
			UTexture2D* Tex = nullptr;
			if (ResolveInside(PushFolder, L.File, File, ReadError))
			{
				Tex = PatchTexture(File, TEXT("Weight_") + L.Name, M, O.bSaveAssets, Log, ReadError);
			}
			else
			{
				Log.Add(FString::Printf(TEXT("STEP FAILED: import %s weightmap: %s"), *L.Name, *ReadError));
			}
			if (!Tex)
			{
				Warnings.Add(FString::Printf(TEXT("could not read the %s weightmap"), *L.Name));
				continue;
			}
			if (!WaitTextureReady(Tex, 5.0, Log))
			{
				Warnings.Add(FString::Printf(TEXT("the %s weightmap was still building in Unreal after %d s, so that paint layer may be "
					"empty; send again"), *L.Name, static_cast<int32>(TextureWaitSeconds)));
			}
			const FName Name(*L.Name);
			Comp->CreateWeightPatch(Name, ELandscapeTexturePatchSourceMode::TextureAsset, ELandscapeTexturePatchAlphaSourceMode::None);
			Comp->SetWeightPatchTextureAsset(Name, Tex);
			Applied.Add(L.Name);
		}
		Log.Add(FString::Printf(TEXT("weight patches: %s"), *PyList(Applied)));
		PruneWeightTextures(M, Applied, Log);
		for (const FString& W : Warnings)
		{
			Log.Add(TEXT("WARNING: ") + W);
		}
		return true;
	}

	// ------------------------------------------------------------------------------------------- the patch

	static ULandscapeTexturePatch* FindPatch(AActor*& OutActor)
	{
		OutActor = nullptr;
		if (UWorld* World = EditorWorld())
		{
			for (TActorIterator<AActor> It(World); It; ++It)
			{
				if (It->GetActorLabel() == PatchLabel)
				{
					if (ULandscapeTexturePatch* Comp = It->FindComponentByClass<ULandscapeTexturePatch>())
					{
						OutActor = *It;
						return Comp;
					}
				}
			}
		}
		return nullptr;
	}

	static ULandscapeTexturePatch* MakePatch(const FVector& Centre, AActor*& OutActor, FRunLog& Log)
	{
		UEditorActorSubsystem* Actors = GEditor->GetEditorSubsystem<UEditorActorSubsystem>();
		AActor* Actor = Actors ? Actors->SpawnActorFromClass(AActor::StaticClass(), Centre) : nullptr;
		if (!Actor)
		{
			return nullptr;
		}
		Actor->SetActorLabel(PatchLabel);
		ULandscapeTexturePatch* Comp = NewObject<ULandscapeTexturePatch>(Actor,
			MakeUniqueObjectName(Actor, ULandscapeTexturePatch::StaticClass(), TEXT("LandscapeTexturePatch")), RF_Transactional);
		Actor->AddInstanceComponent(Comp);
		if (USceneComponent* Root = Actor->GetRootComponent())
		{
			Comp->SetupAttachment(Root);
		}
		else
		{
			Actor->SetRootComponent(Comp);
		}
		Comp->OnComponentCreated();
		Comp->RegisterComponent();
		Actor->SetActorLocation(Centre);
		Log.Add(FString::Printf(TEXT("created patch actor %s"), PatchLabel));
		OutActor = Actor;
		return Comp;
	}

	/** In the windowed editor a new patch edit layer opens a modal dialog; switch it off for the import. */
	struct FNoLayerDialog
	{
		bool bWas = true;
		FNoLayerDialog()
		{
			ULandscapeSettings* Settings = GetMutableDefault<ULandscapeSettings>();
			bWas = Settings->bShowDialogForAutomaticLayerCreation;
			Settings->bShowDialogForAutomaticLayerCreation = false;
		}
		~FNoLayerDialog()
		{
			GetMutableDefault<ULandscapeSettings>()->bShowDialogForAutomaticLayerCreation = bWas;
		}
	};

	static bool ApplyPatch(ALandscape* Land, UTexture2D* Tex, const FMeta& M, const FImportOptions& O, const FString& PushFolder,
		TArray<FString>& Painted, TArray<FString>& Warnings, FRunLog& Log, FString& Error)
	{
		FNoLayerDialog NoDialog;
		const double Ext[2] = {M.SizeM[0] * 100.0, M.SizeM[1] * 100.0};
		const double Lo = M.HeightMinM, Hi = M.HeightMaxM;
		const double Span = FMath::Max(Hi - Lo, 1e-6);
		const FVector2D Corner = TerrainCorner(Land);
		const FVector Centre(Corner.X + Ext[0] / 2.0, Corner.Y + Ext[1] / 2.0, Land->GetActorLocation().Z);

		AActor* Actor = nullptr;
		ULandscapeTexturePatch* Comp = FindPatch(Actor);
		if (!Comp)
		{
			Comp = MakePatch(Centre, Actor, Log);
			if (!Comp)
			{
				Error = TEXT("could not make the patch actor");
				return false;
			}
		}
		else
		{
			Log.Add(FString::Printf(TEXT("reusing patch actor %s"), PatchLabel));
		}
		Actor->Modify();
		Comp->Modify();
		Actor->SetActorLocation(Centre);
		Comp->SetLandscape(Land);
		Comp->SetHeightSourceMode(ELandscapeTexturePatchSourceMode::TextureAsset);
		PatchTextureSettings(Tex, Log);
		Comp->SetHeightTextureAsset(Tex);

		// ZeroToOne: world_cm = (v - zero_in_encoding) * world_space_encoding_scale, so v=0 is lo and v=1 is hi.
		FLandscapeTexturePatchEncodingSettings Encoding;
		Encoding.WorldSpaceEncodingScale = Span * 100.0;
		Encoding.ZeroInEncoding = -Lo / Span;
		Log.Add(FString::Printf(TEXT("encoding ZERO_TO_ONE scale_cm=%.3f zero_in_encoding=%.6f"), Span * 100.0, -Lo / Span));
		Comp->SetHeightEncodingMode(ELandscapeTextureHeightPatchEncoding::ZeroToOne);
		Comp->SetHeightEncodingSettings(Encoding);
		Comp->SetZeroHeightMeaning(ELandscapeTextureHeightPatchZeroHeightMeaning::WorldZero);
		Comp->SetBlendMode(ELandscapeTexturePatchBlendMode::AlphaBlend);
		Comp->SetFalloffMode(ELandscapeTexturePatchFalloffMode::RoundedRectangle);
		Comp->SetUnscaledCoverage(FVector2D(Ext[0], Ext[1]));
		Log.Add(FString::Printf(TEXT("patch unscaled coverage=%s full world size=%s"), *Comp->GetUnscaledCoverage().ToString(),
			*Comp->GetFullUnscaledWorldSize().ToString()));

		FString LayerError;
		if (!ApplyLayers(Land, Comp, M, O, PushFolder, Painted, Warnings, Log, LayerError))
		{
			Log.Add(TEXT("STEP FAILED: material layers: ") + LayerError);
			Painted.Reset();
			Warnings.Add(TEXT("material layers were not applied: ") + LayerError);
		}
		FinishCompiling();
		Comp->RequestLandscapeUpdate();
		Land->ForceLayersFullUpdate();
		return true;
	}

	// ------------------------------------------------------------------------------------------- one push

	static TArray<FString> JsonStrings(const TSharedPtr<FJsonObject>& O, const TCHAR* Field)
	{
		TArray<FString> Out;
		const TArray<TSharedPtr<FJsonValue>>* A = nullptr;
		if (O.IsValid() && O->TryGetArrayField(Field, A))
		{
			for (const TSharedPtr<FJsonValue>& V : *A)
			{
				Out.Add(V->AsString());
			}
		}
		return Out;
	}

	FImportResult ImportPush(const FImportOptions& O, FRunLog& Log)
	{
		FImportResult R;
		bool bMissing = false;
		FString Error;
		const TSharedPtr<FJsonObject> Root = ReadJsonObject(O.Sidecar, bMissing, Error);
		if (!Root.IsValid())
		{
			R.Message = TEXT("exception: ") + (bMissing ? FString::Printf(TEXT("%s not found"), *O.Sidecar) : Error);
			Log.Add(TEXT("FAILED: ") + R.Message);
			return R;
		}
		FMeta M;
		if (!ParseMeta(Root.ToSharedRef(), M, Error))
		{
			R.Message = Error;
			Log.Add(TEXT("FAILED: ") + R.Message);
			return R;
		}
		R.SizeInUnreal = M.SizeInUnreal;
		if (M.bHasSizeInUnreal)
		{
			Log.Add(FString::Printf(TEXT("size in Unreal: %s x real size"), *PyG(M.SizeInUnreal)));
		}
		const FString Png = FPaths::ChangeExtension(O.Sidecar, TEXT("png"));
		Log.Add(FString::Printf(TEXT("sidecar=%s png=%s size=%d"), *O.Sidecar, *Png, M.Vertices));
		if (!IFileManager::Get().FileExists(*Png))
		{
			R.Message = FString::Printf(TEXT("png not found: %s"), *Png);
			Log.Add(TEXT("FAILED: ") + R.Message);
			return R;
		}
		ALandscape* Land = SelectLandscape(O.LandscapeName, R.Warnings, Error, Log);
		if (!Land)
		{
			R.Message = Error;
			Log.Add(TEXT("FAILED: ") + R.Message);
			return R;
		}
		R.Landscape = Land->GetName();
		Log.Add(FString::Printf(TEXT("using landscape %s"), *Land->GetName()));
		Land->Modify();
		if (O.bFit)
		{
			R.Warnings.Append(FitLandscape(Land, M, Log));
			FrameCamera(Land, M, Log);
		}
		const FString ZWarning = WarnZRange(Land, M, Log);
		if (!ZWarning.IsEmpty())
		{
			R.Warnings.Add(ZWarning);
		}
		UTexture2D* Tex = PatchTexture(Png, TEXT("Height"), M, O.bSaveAssets, Log, Error);
		if (!Tex)
		{
			R.Message = TEXT("could not import the png as a texture");
			Log.Add(TEXT("FAILED: ") + R.Message);
			return R;
		}
		const FString PushFolder = FPaths::GetPath(O.Sidecar);
		TArray<FString> Painted, LayerWarnings;
		if (ApplyPatch(Land, Tex, M, O, PushFolder, Painted, LayerWarnings, Log, Error))
		{
			R.PaintLayers = Painted;
			R.Warnings.Append(LayerWarnings);
			R.Message = FString::Printf(TEXT("imported %d x %d onto the texture-patch edit layer"), M.Vertices, M.Vertices);
			if (!Painted.IsEmpty())
			{
				R.Message += FString::Printf(TEXT(" with %d material layers"), Painted.Num());
			}
			R.bOk = true;
			Log.Add(TEXT("import via TEXTURE PATCH (non-destructive edit layer) SUCCEEDED"));
		}
		else
		{
			R.Message = FString::Printf(TEXT("texture patch failed (%s)"), *Error);
			Log.Add(TEXT("STEP FAILED: texture patch path: ") + Error);
		}
		if (R.bOk)
		{
			// Drawn paths as Landscape Splines, by tir_import.apply_splines (T3D import), as the Python bridge does.
			TSharedPtr<FJsonObject> Result;
			FString GlueError;
			if (CallGlue(TEXT("apply_splines"), {O.LayerFolder, Land->GetPathName(), O.Sidecar, PushFolder}, O.bSaveAssets, Result, GlueError))
			{
				R.Splines = JsonStrings(Result, TEXT("splines"));
				R.Warnings.Append(JsonStrings(Result, TEXT("warnings")));
			}
			else
			{
				R.Warnings.Add(FString::Printf(TEXT("drawn paths were not sent as splines (%s)"), *GlueError));
			}
			for (FString Line : JsonStrings(Result, TEXT("log")))
			{
				Line.RemoveFromStart(TEXT("[tir] "));
				Log.Add(TEXT("python: ") + Line);
			}
			if (!R.Splines.IsEmpty())
			{
				R.Message += FString::Printf(TEXT("; %d drawn path(s) as Landscape Splines (guides only)"), R.Splines.Num());
			}
		}
		R.Layers = EditLayerNames(Land);
		Log.Add(FString::Printf(TEXT("edit layers after import: %s"), *PyList(R.Layers)));
		return R;
	}

	// ------------------------------------------------------------------------------------------- size tags

	static FString TagValue(const ALandscape* Land, const TCHAR* Prefix)
	{
		for (const FName& Tag : Land->Tags)
		{
			const FString T = Tag.ToString();
			if (T.StartsWith(Prefix, ESearchCase::CaseSensitive))
			{
				return T.RightChop(FCString::Strlen(Prefix));
			}
		}
		return FString();
	}

	void RecordSizeInUnreal(ALandscape* Land, double SizeInUnreal)
	{
		Land->Modify();
		Land->Tags.RemoveAll([](const FName& Tag)
		{
			const FString T = Tag.ToString();
			return T.StartsWith(SizeTag, ESearchCase::CaseSensitive) || T.StartsWith(ScaleTag, ESearchCase::CaseSensitive);
		});
		const FVector S = Land->GetActorScale3D();
		Land->Tags.Add(FName(*(FString(SizeTag) + PyRepr(SizeInUnreal))));
		Land->Tags.Add(FName(*(FString(ScaleTag) + PyRepr(S.X) + TEXT(",") + PyRepr(S.Y) + TEXT(",") + PyRepr(S.Z))));
	}

	/** (factor pushed, factor now on X, Y, Z): the pushed factor times any rescale since (size_in_unreal_now). */
	static double SizeInUnrealNow(const ALandscape* Land, FVector& OutAxes)
	{
		double Pushed = 1.0;
		const FString SizeText = TagValue(Land, SizeTag);
		double S = 0.0;
		if (!SizeText.IsEmpty() && LexTryParseString(S, *SizeText))
		{
			Pushed = (S >= MinScale && S <= MaxScale) ? S : 1.0;
		}
		OutAxes = FVector(Pushed);
		TArray<FString> Parts;
		TagValue(Land, ScaleTag).ParseIntoArray(Parts, TEXT(","));
		if (Parts.Num() != 3)
		{
			return Pushed;
		}
		double Then[3];
		for (int32 I = 0; I < 3; ++I)
		{
			if (!LexTryParseString(Then[I], *Parts[I]) || !(Then[I] > 0.0))
			{
				return Pushed;
			}
		}
		const FVector Now = Land->GetActorScale3D();
		OutAxes = FVector(Pushed * Now.X / Then[0], Pushed * Now.Y / Then[1], Pushed * Now.Z / Then[2]);
		return Pushed;
	}

	// ------------------------------------------------------------------------------------------- pull

	/**
	 * ALandscapeProxy::LandscapeExportHeightmapToRenderTarget is a UFUNCTION the Landscape module does not export
	 * to other modules, so it is called through reflection, as Blueprint and Python call it.
	 */
	static bool ExportHeightmapToRenderTarget(ALandscape* Land, UTextureRenderTarget2D* Rt)
	{
		UFunction* Fn = Land->FindFunction(TEXT("LandscapeExportHeightmapToRenderTarget"));
		if (!Fn)
		{
			return false;
		}
		TArray<uint8> Params;
		Params.SetNumZeroed(Fn->ParmsSize);
		for (TFieldIterator<FProperty> It(Fn); It && It->HasAnyPropertyFlags(CPF_Parm); ++It)
		{
			It->InitializeValue_InContainer(Params.GetData());
		}
		bool bResult = false;
		FObjectProperty* RtParam = FindFProperty<FObjectProperty>(Fn, TEXT("InRenderTarget"));
		FBoolProperty* RgParam = FindFProperty<FBoolProperty>(Fn, TEXT("InExportHeightIntoRGChannel"));
		FBoolProperty* ProxiesParam = FindFProperty<FBoolProperty>(Fn, TEXT("InExportLandscapeProxies"));
		FBoolProperty* ReturnParam = CastField<FBoolProperty>(Fn->GetReturnProperty());
		if (RtParam && RgParam && ReturnParam)
		{
			RtParam->SetObjectPropertyValue_InContainer(Params.GetData(), Rt);
			RgParam->SetPropertyValue_InContainer(Params.GetData(), true);
			if (ProxiesParam)
			{
				ProxiesParam->SetPropertyValue_InContainer(Params.GetData(), true);
			}
			Land->ProcessEvent(Fn, Params.GetData());
			bResult = ReturnParam->GetPropertyValue_InContainer(Params.GetData());
		}
		for (TFieldIterator<FProperty> It(Fn); It && It->HasAnyPropertyFlags(CPF_Parm); ++It)
		{
			It->DestroyValue_InContainer(Params.GetData());
		}
		return bResult;
	}

	/** Raw 16-bit heights (R high byte, G low byte) on an ExportGrid x ExportGrid grid over the export. */
	static TArray<int32> ExportSamples(UTextureRenderTarget2D* Rt)
	{
		TArray<int32> Out;
		TArray<FFloat16Color> Pixels;
		FTextureRenderTargetResource* Res = Rt->GameThread_GetRenderTargetResource();
		if (!Res || !Res->ReadFloat16Pixels(Pixels) || Pixels.IsEmpty())
		{
			return Out;
		}
		const int32 W = Rt->SizeX, H = Rt->SizeY;
		for (int32 J = 0; J < ExportGrid; ++J)
		{
			for (int32 I = 0; I < ExportGrid; ++I)
			{
				const int32 X = FMath::Clamp(static_cast<int32>((I + 0.5) / ExportGrid * W), 0, W - 1);
				const int32 Y = FMath::Clamp(static_cast<int32>((J + 0.5) / ExportGrid * H), 0, H - 1);
				const FFloat16Color& C = Pixels[Y * W + X];
				Out.Add(FMath::RoundToInt32(C.R.GetFloat() * 255.0f) * 256 + FMath::RoundToInt32(C.G.GetFloat() * 255.0f));
			}
		}
		return Out;
	}

	static TArray<TSharedPtr<FJsonValue>> Numbers(std::initializer_list<double> Values)
	{
		TArray<TSharedPtr<FJsonValue>> Out;
		for (double V : Values)
		{
			Out.Add(MakeShared<FJsonValueNumber>(V));
		}
		return Out;
	}

	TSharedRef<FJsonObject> ExportLandscape(const FString& Folder, const TSharedRef<FJsonObject>& Req, FRunLog& Log)
	{
		const FString Out = FPaths::Combine(Folder, TEXT("pull"));
		IFileManager::Get().MakeDirectory(*Out, true);
		TSharedRef<FJsonObject> Info = MakeShared<FJsonObject>();
		const TSharedPtr<FJsonValue> Seq = Req->TryGetField(TEXT("seq"));
		Info->SetField(TEXT("seq"), Seq.IsValid() ? Seq : MakeShared<FJsonValueNull>());
		Info->SetBoolField(TEXT("ok"), false);
		Info->SetStringField(TEXT("message"), TEXT(""));
		Info->SetField(TEXT("res"), MakeShared<FJsonValueNull>());
		TArray<FString> Warnings;
		auto Finish = [&Info, &Warnings](const FString& Message)
		{
			Info->SetStringField(TEXT("message"), Message);
			Info->SetArrayField(TEXT("warnings"), StringArray(Warnings));
			return Info;
		};

		int32 Res = 1009;
		if (const TSharedPtr<FJsonValue> ResValue = Req->TryGetField(TEXT("res")))
		{
			if (ResValue->Type != EJson::Number || ResValue->AsNumber() != FMath::RoundToDouble(ResValue->AsNumber()))
			{
				return Finish(TEXT("pull.json: res must be a whole number"));
			}
			Res = static_cast<int32>(FMath::Clamp(ResValue->AsNumber(), -1.0e9, 1.0e9));
		}
		const int32 Clamped = FMath::Clamp(Res, 2, MaxExportRes);
		if (Clamped != Res)
		{
			Warnings.Add(FString::Printf(TEXT("pull size %d is outside 2 to %d; used %d"), Res, MaxExportRes, Clamped));
		}
		Res = Clamped;
		Info->SetNumberField(TEXT("res"), Res);

		// The landscape the last push went to (its ack records the name); a pull may also name one itself.
		FString Name;
		if (!Req->TryGetStringField(TEXT("landscape"), Name))
		{
			bool bMissing = false;
			FString Ignored;
			if (const TSharedPtr<FJsonObject> Last = ReadJsonObject(FPaths::Combine(Folder, TEXT("ack.json")), bMissing, Ignored))
			{
				Last->TryGetStringField(TEXT("landscape"), Name);
			}
		}
		FString Error;
		ALandscape* Land = SelectLandscape(Name, Warnings, Error, Log);
		if (!Land)
		{
			return Finish(Error);
		}
		UWorld* World = EditorWorld();
		Land->ForceLayersFullUpdate();
		// Keep the landscape's aspect: `res` is the long side.
		FVector Origin, Extent;
		Land->GetActorBounds(false, Origin, Extent);
		const double SizeM[2] = {Extent.X * 2.0 / 100.0, Extent.Y * 2.0 / 100.0};
		const double OriginM[2] = {(Origin.X - Extent.X) / 100.0, (Origin.Y - Extent.Y) / 100.0};
		int32 W = Res, H = Res;
		if (SizeM[0] > SizeM[1])
		{
			H = FMath::Max(2, FMath::RoundToInt32(Res * SizeM[1] / SizeM[0]));
		}
		else if (SizeM[1] > SizeM[0])
		{
			W = FMath::Max(2, FMath::RoundToInt32(Res * SizeM[0] / SizeM[1]));
		}
		for (const TCHAR* Old : {TEXT("landscape.exr"), TEXT("landscape.json")})
		{
			IFileManager::Get().Delete(*FPaths::Combine(Out, Old), false, true, true);
		}
		UTextureRenderTarget2D* Rt = UKismetRenderingLibrary::CreateRenderTarget2D(World, W, H, RTF_RGBA16f);
		bool bOk = false;
		TArray<int32> Raw;
		for (int32 Attempt = 0; Attempt < ExportAttempts; ++Attempt)
		{
			if (Attempt)
			{
				Land->ForceLayersFullUpdate();
			}
			// After a level is reopened the heightmaps may still be compiling, and the export reads Unreal's black
			// placeholder until they finish. A uniform non-zero export is a landscape that really is flat.
			FinishCompiling();
			bOk = ExportHeightmapToRenderTarget(Land, Rt);
			Raw = ExportSamples(Rt);
			if (bOk && Raw.ContainsByPredicate([](int32 V) { return V != 0; }))
			{
				break;
			}
		}
		if (!bOk)
		{
			return Finish(TEXT("Unreal could not export the landscape's heights; try the pull again"));
		}
		if (!Raw.ContainsByPredicate([](int32 V) { return V != 0; }))
		{
			Log.Add(FString::Printf(TEXT("bridge: pull: empty (all-zero) export after %d tries"), ExportAttempts));
			return Finish(FString::Printf(TEXT("Unreal was not ready to export the landscape: its heights came back empty after %d tries, so "
				"nothing was pulled. Wait a moment and pull again."), ExportAttempts));
		}
		UKismetRenderingLibrary::ExportRenderTarget(World, Rt, Out, TEXT("landscape.exr"));
		const FTransform T = Land->GetActorTransform();
		TSharedRef<FJsonObject> Side = MakeShared<FJsonObject>();
		Side->SetStringField(TEXT("generator"), TEXT("unreal-landscape"));
		Side->SetStringField(TEXT("format"), TEXT("exr-rg16"));
		Side->SetNumberField(TEXT("width"), W);
		Side->SetNumberField(TEXT("height"), H);
		TSharedRef<FJsonObject> ExtentObj = MakeShared<FJsonObject>();
		ExtentObj->SetArrayField(TEXT("origin_m"), Numbers({OriginM[0], OriginM[1]}));
		ExtentObj->SetArrayField(TEXT("size_m"), Numbers({SizeM[0], SizeM[1]}));
		Side->SetObjectField(TEXT("extent"), ExtentObj);
		Side->SetNumberField(TEXT("z_cm"), T.GetTranslation().Z);
		Side->SetNumberField(TEXT("scale_z"), T.GetScale3D().Z);
		Side->SetNumberField(TEXT("xy_scale"), T.GetScale3D().X);
		Side->SetStringField(TEXT("landscape"), Land->GetName());
		Side->SetField(TEXT("seq"), Seq.IsValid() ? Seq : MakeShared<FJsonValueNull>());
		Side->SetArrayField(TEXT("layers"), StringArray(EditLayerNames(Land)));
		FVector Axes;
		const double Pushed = SizeInUnrealNow(Land, Axes);
		Side->SetNumberField(TEXT("size_in_unreal"), Axes.X);
		Side->SetArrayField(TEXT("size_in_unreal_axes"), Numbers({Axes.X, Axes.Y, Axes.Z}));
		Side->SetNumberField(TEXT("pushed_size_in_unreal"), Pushed);
		if (FMath::Abs(Axes.X - Pushed) > 1e-6 * Pushed || FMath::Abs(Axes.Y - Pushed) > 1e-6 * Pushed || FMath::Abs(Axes.Z - Pushed) > 1e-6 * Pushed)
		{
			Warnings.Add(RescaledWarning);
		}
		WriteJsonAtomic(FPaths::Combine(Out, TEXT("landscape.json")), Side);
		const bool bWritten = IFileManager::Get().FileExists(*FPaths::Combine(Out, TEXT("landscape.exr")));
		Info->SetBoolField(TEXT("ok"), bWritten);
		return Finish(bWritten ? FString::Printf(TEXT("exported %s at %d x %d"), *Land->GetName(), W, H) : FString(TEXT("export failed")));
	}
}
