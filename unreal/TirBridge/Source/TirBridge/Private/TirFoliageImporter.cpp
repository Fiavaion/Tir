// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#include "TirFoliageImporter.h"

#include "AssetRegistry/AssetRegistryModule.h"
#include "Builders/CubeBuilder.h"
#include "Components/InstancedStaticMeshComponent.h"
#include "EditorAssetLibrary.h"
#include "Editor.h"
#include "Elements/IO/PCGLoadAssetElement.h"
#include "Elements/PCGStaticMeshSpawner.h"
#include "Engine/StaticMesh.h"
#include "Engine/Texture2D.h"
#include "EngineUtils.h"
#include "Landscape.h"
#include "AssetToolsModule.h"
#include "IAssetTools.h"
#include "Factories/MaterialFactoryNew.h"
#include "Factories/MaterialInstanceConstantFactoryNew.h"
#include "MaterialEditingLibrary.h"
#include "Materials/Material.h"
#include "Materials/MaterialExpressionScalarParameter.h"
#include "Materials/MaterialExpressionVectorParameter.h"
#include "Materials/MaterialInstanceConstant.h"
#include "MeshDescription.h"
#include "MeshSelectors/PCGMeshSelectorWeighted.h"
#include "Misc/FileHelper.h"
#include "Misc/Paths.h"
#include "PCGCommon.h"
#include "PCGComponent.h"
#include "PCGData.h"
#include "PCGDataAsset.h"
#include "PCGGraph.h"
#include "PCGNode.h"
#include "PCGVolume.h"
#include "Subsystems/PCGSubsystem.h"
#include "Data/PCGPointData.h"
#include "StaticMeshAttributes.h"
#include "Subsystems/EditorActorSubsystem.h"
#include "TirBridgeProtocol.h"
#include "TirEditorUtil.h"
#include "TirFoliageLayers.h"
#include "UObject/Package.h"

using namespace TirBridge;

namespace
{
	const TCHAR* FoliageDir = TEXT("/Game/Tir/Foliage");
	const TCHAR* LayersAsset = TEXT("/Game/Tir/Foliage/TirFoliageLayers");
	const TCHAR* VolumeTag = TEXT("TirFoliage:");
	constexpr int64 MaxInstances = 50'000'000;

	/** An asset-name-safe form of a layer name: ASCII letters and digits, everything else "_". */
	FString Slug(const FString& Name)
	{
		FString Out;
		for (TCHAR C : Name)
		{
			const bool bOk = (C >= '0' && C <= '9') || (C >= 'a' && C <= 'z') || (C >= 'A' && C <= 'Z');
			Out.AppendChar(bOk ? C : TEXT('_'));
		}
		while (Out.Contains(TEXT("__")))
		{
			Out.ReplaceInline(TEXT("__"), TEXT("_"));
		}
		Out.TrimCharInline(TEXT('_'), nullptr);
		return Out.IsEmpty() ? FString(TEXT("Layer")) : Out.Left(48);
	}

	template <typename T>
	T* NewAsset(const FString& Dir, const FString& Name)
	{
		UPackage* Package = CreatePackage(*FString::Printf(TEXT("%s/%s"), *Dir, *Name));
		T* Asset = NewObject<T>(Package, *Name, RF_Public | RF_Standalone | RF_Transactional);
		FAssetRegistryModule::AssetCreated(Asset);
		Package->MarkPackageDirty();
		return Asset;
	}

	template <typename T>
	T* LoadTirAsset(const FString& Path)
	{
		return UEditorAssetLibrary::DoesAssetExist(Path) ? Cast<T>(UEditorAssetLibrary::LoadAsset(Path)) : nullptr;
	}

	// ----------------------------------------------------------------------------------- placeholder meshes

	/** Triangles (three corners each) for a placeholder mesh, in centimetres, base at Z 0. */
	struct FShape
	{
		TArray<FVector3f> Tris;
		/** Material slot of each triangle (0 trunk or stem, 1 crown, head or the whole). */
		TArray<int32> Slots;
		int32 Slot = 0;

		void Tri(const FVector3f& A, const FVector3f& B, const FVector3f& C)
		{
			Tris.Append({A, B, C});
			Slots.Add(Slot);
		}
		void Quad(const FVector3f& A, const FVector3f& B, const FVector3f& C, const FVector3f& D)
		{
			Tri(A, B, C);
			Tri(A, C, D);
		}
		/** A ring of `Sides` from radius R0 at Z0 to R1 at Z1 (R1 0: a cone), closed at the bottom. */
		void Frustum(float R0, float R1, float Z0, float Z1, int32 Sides)
		{
			for (int32 I = 0; I < Sides; ++I)
			{
				const float A0 = 2.f * PI * I / Sides, A1 = 2.f * PI * (I + 1) / Sides;
				const FVector3f B0(R0 * FMath::Cos(A0), R0 * FMath::Sin(A0), Z0), B1(R0 * FMath::Cos(A1), R0 * FMath::Sin(A1), Z0);
				const FVector3f T0(R1 * FMath::Cos(A0), R1 * FMath::Sin(A0), Z1), T1(R1 * FMath::Cos(A1), R1 * FMath::Sin(A1), Z1);
				Quad(B0, B1, T1, T0);
				Tri(FVector3f(0, 0, Z0), B1, B0);
				if (R1 > 0.f)
				{
					Tri(FVector3f(0, 0, Z1), T0, T1);
				}
			}
		}
		/** An octahedron with half-sizes RX, RY, RZ around C. */
		void Octahedron(const FVector3f& C, float RX, float RY, float RZ)
		{
			const FVector3f P[6] = {C + FVector3f(RX, 0, 0), C + FVector3f(0, RY, 0), C + FVector3f(-RX, 0, 0), C + FVector3f(0, -RY, 0),
				C + FVector3f(0, 0, RZ), C + FVector3f(0, 0, -RZ)};
			for (int32 I = 0; I < 4; ++I)
			{
				Tri(P[I], P[(I + 1) % 4], P[4]);
				Tri(P[(I + 1) % 4], P[I], P[5]);
			}
		}
		/** Two crossed upright cards, W wide and H tall. */
		void Cross(float W, float H)
		{
			Quad(FVector3f(-W / 2, 0, 0), FVector3f(W / 2, 0, 0), FVector3f(W / 2, 0, H), FVector3f(-W / 2, 0, H));
			Quad(FVector3f(0, -W / 2, 0), FVector3f(0, W / 2, 0), FVector3f(0, W / 2, H), FVector3f(0, -W / 2, H));
		}
		void Box(float S)
		{
			const float H = S / 2;
			const FVector3f V[8] = {{-H, -H, 0}, {H, -H, 0}, {H, H, 0}, {-H, H, 0}, {-H, -H, S}, {H, -H, S}, {H, H, S}, {-H, H, S}};
			Quad(V[0], V[1], V[2], V[3]);
			Quad(V[4], V[5], V[6], V[7]);
			for (int32 I = 0; I < 4; ++I)
			{
				Quad(V[I], V[(I + 1) % 4], V[(I + 1) % 4 + 4], V[I + 4]);
			}
		}
	};

	/** /Game/Tir/Foliage/Materials/M_TirFoliage: one colour ("Colour") and a roughness, made once. */
	UMaterial* FoliageBaseMaterial(bool bSave, FRunLog& Log)
	{
		const FString Dir = FString(FoliageDir) + TEXT("/Materials");
		if (UMaterial* Have = LoadTirAsset<UMaterial>(Dir + TEXT("/M_TirFoliage")))
		{
			return Have;
		}
		UMaterial* Mat = Cast<UMaterial>(FAssetToolsModule::GetModule().Get().CreateAsset(TEXT("M_TirFoliage"), Dir, UMaterial::StaticClass(),
			NewObject<UMaterialFactoryNew>()));
		if (!Mat)
		{
			return nullptr;
		}
		auto* Colour = Cast<UMaterialExpressionVectorParameter>(
			UMaterialEditingLibrary::CreateMaterialExpression(Mat, UMaterialExpressionVectorParameter::StaticClass(), -400, 0));
		Colour->ParameterName = TEXT("Colour");
		Colour->DefaultValue = FLinearColor(0.2f, 0.2f, 0.2f, 1.f);
		UMaterialEditingLibrary::ConnectMaterialProperty(Colour, FString(), MP_BaseColor);
		auto* Rough = Cast<UMaterialExpressionScalarParameter>(
			UMaterialEditingLibrary::CreateMaterialExpression(Mat, UMaterialExpressionScalarParameter::StaticClass(), -400, 200));
		Rough->ParameterName = TEXT("Roughness");
		Rough->DefaultValue = 0.85f;
		UMaterialEditingLibrary::ConnectMaterialProperty(Rough, FString(), MP_Roughness);
		UMaterialEditingLibrary::RecompileMaterial(Mat);
		Log.Add(FString::Printf(TEXT("created material %s/M_TirFoliage"), *Dir));
		SaveTirAsset(Mat, bSave, Log);
		return Mat;
	}

	/** MI_TirFoliage_<Name>, a tint of M_TirFoliage, made once: an artist's later change to it is kept. */
	UMaterialInterface* FoliageMaterial(const FString& Name, const FLinearColor& Colour, bool bSave, FRunLog& Log)
	{
		const FString Dir = FString(FoliageDir) + TEXT("/Materials");
		const FString AssetName = TEXT("MI_TirFoliage_") + Name;
		if (UMaterialInterface* Have = LoadTirAsset<UMaterialInterface>(Dir + TEXT("/") + AssetName))
		{
			return Have;
		}
		UMaterial* Base = FoliageBaseMaterial(bSave, Log);
		UMaterialInstanceConstant* Mi = Base ? Cast<UMaterialInstanceConstant>(FAssetToolsModule::GetModule().Get().CreateAsset(AssetName, Dir,
			UMaterialInstanceConstant::StaticClass(), NewObject<UMaterialInstanceConstantFactoryNew>())) : nullptr;
		if (!Mi)
		{
			return nullptr;
		}
		UMaterialEditingLibrary::SetMaterialInstanceParent(Mi, Base);
		UMaterialEditingLibrary::SetMaterialInstanceVectorParameterValue(Mi, TEXT("Colour"), Colour);
		UMaterialEditingLibrary::UpdateMaterialInstance(Mi);
		SaveTirAsset(Mi, bSave, Log);
		return Mi;
	}

	/** True for a slot nobody has chosen a material for (empty, or the engine's default). */
	bool UnsetMaterial(const UMaterialInterface* M)
	{
		return M == nullptr || M == UMaterial::GetDefaultMaterial(MD_Surface);
	}

	/**
	 * /Game/Tir/Foliage/Meshes/<Name> from `Shape`, made once (an existing mesh is never replaced). `Materials` go
	 * into its slots; on a mesh that exists they fill only slots still on the default material (meshes made before
	 * the tinted materials), never one an artist changed.
	 */
	UStaticMesh* PlaceholderMesh(const FString& Name, const FShape& Shape, const TArray<UMaterialInterface*>& Materials, bool bSave, FRunLog& Log)
	{
		const FString Dir = FString(FoliageDir) + TEXT("/Meshes");
		if (UStaticMesh* Have = LoadTirAsset<UStaticMesh>(Dir + TEXT("/") + Name))
		{
			bool bChanged = false;
			TArray<FStaticMaterial>& Slots = Have->GetStaticMaterials();
			for (int32 I = 0; I < Slots.Num() && I < Materials.Num(); ++I)
			{
				if (Materials[I] && UnsetMaterial(Slots[I].MaterialInterface))
				{
					if (!bChanged)
					{
						Have->Modify();
					}
					Slots[I].MaterialInterface = Materials[I];
					bChanged = true;
				}
			}
			if (bChanged)
			{
				Have->PostEditChange();
				SaveTirAsset(Have, bSave, Log);
			}
			return Have;
		}
		FMeshDescription Desc;
		FStaticMeshAttributes Attr(Desc);
		Attr.Register();
		int32 NumSlots = 1;
		for (int32 S : Shape.Slots)
		{
			NumSlots = FMath::Max(NumSlots, S + 1);
		}
		TArray<FPolygonGroupID> Groups;
		for (int32 S = 0; S < NumSlots; ++S)
		{
			const FPolygonGroupID G = Desc.CreatePolygonGroup();
			Attr.GetPolygonGroupMaterialSlotNames()[G] = FName(*FString::Printf(TEXT("Slot%d"), S));
			Groups.Add(G);
		}
		TVertexAttributesRef<FVector3f> Positions = Attr.GetVertexPositions();
		TVertexInstanceAttributesRef<FVector3f> Normals = Attr.GetVertexInstanceNormals();
		TVertexInstanceAttributesRef<FVector2f> UVs = Attr.GetVertexInstanceUVs();
		// Every face both ways round, so the placeholders show from any side with any material.
		for (int32 Side = 0; Side < 2; ++Side)
		{
			for (int32 T = 0; T + 2 < Shape.Tris.Num(); T += 3)
			{
				FVector3f C[3] = {Shape.Tris[T], Shape.Tris[T + 1], Shape.Tris[T + 2]};
				if (Side)
				{
					Swap(C[1], C[2]);
				}
				const FVector3f N = FVector3f::CrossProduct(C[2] - C[0], C[1] - C[0]).GetSafeNormal();
				TArray<FVertexInstanceID, TFixedAllocator<3>> Corners;
				for (const FVector3f& P : C)
				{
					const FVertexID V = Desc.CreateVertex();
					Positions[V] = P;
					const FVertexInstanceID I = Desc.CreateVertexInstance(V);
					Normals[I] = N;
					UVs[I] = FVector2f(P.X / 100.f, P.Z / 100.f);
					Corners.Add(I);
				}
				Desc.CreateTriangle(Groups[Shape.Slots[T / 3]], Corners);
			}
		}
		UStaticMesh* Mesh = NewAsset<UStaticMesh>(Dir, Name);
		for (int32 S = 0; S < NumSlots; ++S)
		{
			UMaterialInterface* M = Materials.IsValidIndex(S) && Materials[S] ? Materials[S] : UMaterial::GetDefaultMaterial(MD_Surface);
			const FName SlotName(*FString::Printf(TEXT("Slot%d"), S));
			Mesh->GetStaticMaterials().Add(FStaticMaterial(M, SlotName, SlotName));
		}
		FStaticMeshSourceModel& Source = Mesh->AddSourceModel();
		Source.BuildSettings.bRecomputeNormals = false;
		Source.BuildSettings.bRecomputeTangents = true;
		Source.BuildSettings.bGenerateLightmapUVs = false;
		Mesh->CreateMeshDescription(0, MoveTemp(Desc));
		Mesh->CommitMeshDescription(0);
		Mesh->Build(true);
		Mesh->PostEditChange();
		Log.Add(FString::Printf(TEXT("made placeholder mesh %s/%s"), *Dir, *Name));
		SaveTirAsset(Mesh, bSave, Log);
		return Mesh;
	}

	/**
	 * Placeholder mesh per layer kind, made on first use, each with tinted materials (two slots for trees and flowers:
	 * trunk or stem, then crown or head). Colours are linear.
	 */
	TMap<FString, UStaticMesh*> Placeholders(bool bSave, FRunLog& Log)
	{
		auto Mat = [bSave, &Log](const TCHAR* Name, float R, float G, float B) { return FoliageMaterial(Name, FLinearColor(R, G, B, 1.f), bSave, Log); };
		UMaterialInterface* Bark = Mat(TEXT("Bark"), 0.10f, 0.06f, 0.03f);
		UMaterialInterface* Grass = Mat(TEXT("Grass"), 0.22f, 0.42f, 0.10f);
		FShape Conifer;
		Conifer.Frustum(30.f, 25.f, 0.f, 200.f, 8);
		Conifer.Slot = 1;
		Conifer.Frustum(300.f, 0.f, 150.f, 1000.f, 10);
		FShape Broadleaf;
		Broadleaf.Frustum(35.f, 30.f, 0.f, 350.f, 8);
		Broadleaf.Slot = 1;
		Broadleaf.Octahedron(FVector3f(0, 0, 600.f), 380.f, 380.f, 300.f);
		FShape Shrub;
		Shrub.Octahedron(FVector3f(0, 0, 70.f), 90.f, 90.f, 70.f);
		FShape Plant;
		Plant.Cross(60.f, 50.f);
		FShape Flowers;
		Flowers.Cross(50.f, 45.f);
		Flowers.Slot = 1;
		Flowers.Octahedron(FVector3f(12.f, 0, 50.f), 7.f, 7.f, 6.f);
		Flowers.Octahedron(FVector3f(-10.f, 8.f, 46.f), 6.f, 6.f, 5.f);
		Flowers.Octahedron(FVector3f(0, -12.f, 42.f), 6.f, 6.f, 5.f);
		FShape Rock;
		Rock.Octahedron(FVector3f(0, 0, 25.f), 90.f, 70.f, 55.f);
		FShape Marker;
		Marker.Box(100.f);
		TMap<FString, UStaticMesh*> Out;
		Out.Add(TEXT("conifer"), PlaceholderMesh(TEXT("SM_TirConifer"), Conifer, {Bark, Mat(TEXT("Conifer"), 0.02f, 0.08f, 0.03f)}, bSave, Log));
		Out.Add(TEXT("broadleaf"), PlaceholderMesh(TEXT("SM_TirBroadleaf"), Broadleaf, {Bark, Mat(TEXT("Broadleaf"), 0.06f, 0.20f, 0.04f)}, bSave, Log));
		Out.Add(TEXT("shrubs"), PlaceholderMesh(TEXT("SM_TirShrub"), Shrub, {Mat(TEXT("Shrub"), 0.16f, 0.17f, 0.05f)}, bSave, Log));
		Out.Add(TEXT("grass"), PlaceholderMesh(TEXT("SM_TirPlant"), Plant, {Grass}, bSave, Log));
		Out.Add(TEXT("flowers"), PlaceholderMesh(TEXT("SM_TirFlowers"), Flowers, {Grass, Mat(TEXT("Flower"), 0.75f, 0.18f, 0.45f)}, bSave, Log));
		Out.Add(TEXT("rocks"), PlaceholderMesh(TEXT("SM_TirRock"), Rock, {Mat(TEXT("Rock"), 0.25f, 0.25f, 0.24f)}, bSave, Log));
		Out.Add(TEXT("custom"), PlaceholderMesh(TEXT("SM_TirMarker"), Marker, {Mat(TEXT("Marker"), 0.60f, 0.30f, 0.05f)}, bSave, Log));
		return Out;
	}

	/** TirFoliageLayers, created on first use; kinds it lacks get their placeholder. Existing entries are never changed. */
	UTirFoliageLayers* EnsureLayersAsset(const TArray<FTirFoliageLayer>& Layers, bool bSave, FRunLog& Log)
	{
		UTirFoliageLayers* Asset = LoadTirAsset<UTirFoliageLayers>(LayersAsset);
		const bool bNew = Asset == nullptr;
		if (bNew)
		{
			Asset = NewAsset<UTirFoliageLayers>(FoliageDir, TEXT("TirFoliageLayers"));
			Log.Add(FString::Printf(TEXT("created %s (choose the foliage meshes there)"), LayersAsset));
		}
		bool bChanged = bNew;
		TMap<FString, UStaticMesh*> Defaults;
		for (const FTirFoliageLayer& L : Layers)
		{
			const FString Kind = L.Kind.IsEmpty() ? FString(TEXT("custom")) : L.Kind;
			if (Asset->Kinds.Contains(Kind))
			{
				continue;
			}
			if (Defaults.IsEmpty())
			{
				Defaults = Placeholders(bSave, Log);
			}
			UStaticMesh* Mesh = Defaults.Contains(Kind) ? Defaults[Kind] : Defaults[TEXT("custom")];
			FTirFoliageMeshList List;
			List.Meshes.Add(FTirFoliageMesh{Mesh, 1});
			Asset->Modify();
			Asset->Kinds.Add(Kind, List);
			bChanged = true;
		}
		if (bChanged)
		{
			Asset->MarkPackageDirty();
			SaveTirAsset(Asset, bSave, Log);
		}
		return Asset;
	}

	/** The meshes for a layer: by name, else by kind, else custom. */
	TArray<FTirFoliageMesh> MeshesFor(const UTirFoliageLayers* Asset, const FString& Name, const FString& Kind)
	{
		if (const FTirFoliageMeshList* ByName = Asset->Layers.Find(Name); ByName && !ByName->Meshes.IsEmpty())
		{
			return ByName->Meshes;
		}
		if (const FTirFoliageMeshList* ByKind = Asset->Kinds.Find(Kind); ByKind && !ByKind->Meshes.IsEmpty())
		{
			return ByKind->Meshes;
		}
		if (const FTirFoliageMeshList* Custom = Asset->Kinds.Find(TEXT("custom")))
		{
			return Custom->Meshes;
		}
		return {};
	}

	// ----------------------------------------------------------------------------------- PCG

	void SetSpawnerMeshes(UPCGStaticMeshSpawnerSettings* Spawner, const TArray<FTirFoliageMesh>& Meshes)
	{
		Spawner->Modify();
		Spawner->SetMeshSelectorType(UPCGMeshSelectorWeighted::StaticClass());
		UPCGMeshSelectorWeighted* Selector = CastChecked<UPCGMeshSelectorWeighted>(Spawner->MeshSelectorParameters);
		Selector->MeshEntries.Reset();
		for (const FTirFoliageMesh& M : Meshes)
		{
			if (!M.Mesh.IsNull())
			{
				Selector->MeshEntries.Emplace(M.Mesh, FMath::Max(1, M.Weight));
			}
		}
		// Changes the settings' identity, so PCG does not reuse a cached result with the old meshes.
		Spawner->PostEditChange();
	}

	/** The graph's Load PCG Data Asset and Static Mesh Spawner nodes' settings. */
	void FindNodes(UPCGGraph* Graph, UPCGLoadDataAssetSettings*& OutLoad, UPCGStaticMeshSpawnerSettings*& OutSpawner)
	{
		OutLoad = nullptr;
		OutSpawner = nullptr;
		for (UPCGNode* Node : Graph->GetNodes())
		{
			if (!Node)
			{
				continue;
			}
			if (UPCGLoadDataAssetSettings* L = Cast<UPCGLoadDataAssetSettings>(Node->GetSettings()))
			{
				OutLoad = L;
			}
			if (UPCGStaticMeshSpawnerSettings* S = Cast<UPCGStaticMeshSpawnerSettings>(Node->GetSettings()))
			{
				OutSpawner = S;
			}
		}
	}

	/** PCG_<slug>: Load PCG Data Asset (the layer's points) -> Static Mesh Spawner (the layer's meshes). */
	UPCGGraph* EnsureGraph(const FString& LayerSlug, UPCGDataAsset* Points, const TArray<FTirFoliageMesh>& Meshes, bool bSave, FRunLog& Log)
	{
		const FString Dir = FString(FoliageDir) + TEXT("/Graphs");
		const FString Name = TEXT("PCG_") + LayerSlug;
		UPCGGraph* Graph = LoadTirAsset<UPCGGraph>(Dir + TEXT("/") + Name);
		UPCGLoadDataAssetSettings* Load = nullptr;
		UPCGStaticMeshSpawnerSettings* Spawner = nullptr;
		if (Graph)
		{
			FindNodes(Graph, Load, Spawner);
		}
		if (!Graph || !Load || !Spawner)
		{
			if (!Graph)
			{
				Graph = NewAsset<UPCGGraph>(Dir, Name);
			}
			UPCGSettings* LoadSettings = nullptr;
			UPCGNode* LoadNode = Graph->AddNodeOfType(UPCGLoadDataAssetSettings::StaticClass(), LoadSettings);
			UPCGSettings* SpawnSettings = nullptr;
			UPCGNode* SpawnNode = Graph->AddNodeOfType(UPCGStaticMeshSpawnerSettings::StaticClass(), SpawnSettings);
			Load = CastChecked<UPCGLoadDataAssetSettings>(LoadSettings);
			Spawner = CastChecked<UPCGStaticMeshSpawnerSettings>(SpawnSettings);
			Load->Asset = Points;
			Load->bSynchronousLoad = true;
			Load->UpdateFromData(true);
			LoadNode->UpdateAfterSettingsChangeDuringCreation();
			Graph->AddEdge(LoadNode, PCGPinConstants::DefaultOutputLabel, SpawnNode, PCGPinConstants::DefaultInputLabel);
			Log.Add(FString::Printf(TEXT("created PCG graph %s/%s"), *Dir, *Name));
		}
		else if (Load->Asset.Get() != Points)
		{
			Load->Modify();
			Load->Asset = Points;
			Load->UpdateFromData(true);
		}
		SetSpawnerMeshes(Spawner, Meshes);
		Graph->ForceNotificationForEditor(EPCGChangeType::Settings);
		Graph->MarkPackageDirty();
		SaveTirAsset(Graph, bSave, Log);
		return Graph;
	}

	/** The volume carrying a layer's graph: found by its tag, else made, over the whole terrain. */
	APCGVolume* EnsureVolume(const FString& LayerSlug, const FString& LayerName, const FBox& Bounds, FRunLog& Log)
	{
		UWorld* World = EditorWorld();
		const FName Tag(*(FString(VolumeTag) + LayerSlug));
		APCGVolume* Volume = nullptr;
		for (TActorIterator<APCGVolume> It(World); It; ++It)
		{
			if (It->Tags.Contains(Tag))
			{
				Volume = *It;
				break;
			}
		}
		if (!Volume)
		{
			UEditorActorSubsystem* Actors = GEditor->GetEditorSubsystem<UEditorActorSubsystem>();
			Volume = Cast<APCGVolume>(Actors->SpawnActorFromClass(APCGVolume::StaticClass(), Bounds.GetCenter()));
			if (!Volume)
			{
				return nullptr;
			}
			UCubeBuilder* Builder = NewObject<UCubeBuilder>();
			Builder->X = Builder->Y = Builder->Z = 200.f;
			Builder->Build(World, Volume);
			Volume->Tags.Add(Tag);
			Log.Add(FString::Printf(TEXT("created PCG volume for foliage layer %s"), *LayerName));
		}
		Volume->Modify();
		Volume->SetActorLabel(TEXT("TirFoliage ") + LayerName);
		const FVector Size = Bounds.GetSize().ComponentMax(FVector(100.0));
		const FTransform Want(FRotator::ZeroRotator, Bounds.GetCenter(), Size / 200.0);
		if (!Volume->GetActorTransform().Equals(Want, 0.01))
		{
			// What PCG generated is attached to the volume and would move and scale with it, and a regeneration that
			// reuses those components keeps the stale transform; clear it first, so it is generated afresh in place.
			if (Volume->PCGComponent)
			{
				Volume->PCGComponent->CleanupLocalImmediate(true);
			}
			Volume->SetActorTransform(Want);
		}
		return Volume;
	}

	/** Linear, grayscale, no mips: the density as PCG's texture sampler should read it. */
	void ImportDensity(const FString& File, const FString& LayerSlug, bool bSave, TArray<FString>& Warnings, FRunLog& Log)
	{
		FString Error;
		UTexture2D* Tex = ImportTexture(File, FString(FoliageDir) + TEXT("/Density"), TEXT("T_Density_") + LayerSlug, true, Error);
		if (!Tex)
		{
			Warnings.Add(FString::Printf(TEXT("the density map %s was not imported: %s"), *FPaths::GetCleanFilename(File), *Error));
			return;
		}
		Tex->Modify();
		Tex->SRGB = false;
		Tex->CompressionSettings = TC_Grayscale;
		Tex->MipGenSettings = TMGS_NoMipmaps;
		Tex->PostEditChange();
		SaveTirAsset(Tex, bSave, Log);
	}
}

bool FTirPcgFoliageImporter::ReadInstances(const FString& Path, TArray<FTirFoliageInstance>& Out, FString& OutError)
{
	TArray<uint8> Bytes;
	if (!FFileHelper::LoadFileToArray(Bytes, *Path))
	{
		OutError = TEXT("instances.bin could not be read");
		return false;
	}
	if (Bytes.Num() < 16 || FMemory::Memcmp(Bytes.GetData(), "TIRFOL01", 8) != 0)
	{
		OutError = TEXT("instances.bin is not a TIRFOL01 file");
		return false;
	}
	uint64 Count = 0;
	FMemory::Memcpy(&Count, Bytes.GetData() + 8, 8);
	if (Count > static_cast<uint64>(MaxInstances) || static_cast<uint64>(Bytes.Num()) != 16 + Count * 24)
	{
		OutError = FString::Printf(TEXT("instances.bin says %llu instances but holds %d bytes"), static_cast<unsigned long long>(Count), Bytes.Num());
		return false;
	}
	Out.SetNum(static_cast<int32>(Count));
	for (int32 I = 0; I < Out.Num(); ++I)
	{
		const uint8* R = Bytes.GetData() + 16 + I * 24;
		FTirFoliageInstance& D = Out[I];
		FMemory::Memcpy(&D.XM, R, 4);
		FMemory::Memcpy(&D.YM, R + 4, 4);
		FMemory::Memcpy(&D.ZM, R + 8, 4);
		FMemory::Memcpy(&D.YawDeg, R + 12, 4);
		FMemory::Memcpy(&D.Scale, R + 16, 4);
		FMemory::Memcpy(&D.Layer, R + 20, 4);
		if (!FMath::IsFinite(D.XM) || !FMath::IsFinite(D.YM) || !FMath::IsFinite(D.ZM) || !FMath::IsFinite(D.YawDeg) || !(D.Scale > 0.f)
			|| !FMath::IsFinite(D.Scale))
		{
			OutError = FString::Printf(TEXT("instances.bin record %d is not a valid instance"), I);
			return false;
		}
	}
	return true;
}

static bool NumberAt(const TSharedPtr<FJsonObject>& O, const TCHAR* Field, int32 Index, double& Out)
{
	const TArray<TSharedPtr<FJsonValue>>* A = nullptr;
	if (!O.IsValid() || !O->TryGetArrayField(Field, A) || !A->IsValidIndex(Index) || (*A)[Index]->Type != EJson::Number)
	{
		return false;
	}
	Out = (*A)[Index]->AsNumber();
	return FMath::IsFinite(Out);
}

FTirFoliageResult FTirPcgFoliageImporter::Import(const FTirFoliageRequest& Request, FRunLog& Log)
{
	// A push replaces each layer's points under the same asset path, so the graphs' settings look unchanged to PCG:
	// drop its cached results first, or a volume generated earlier would get the old points again. (This also runs a
	// garbage collection in the editor, so it comes before this import holds any new object.)
	if (UPCGSubsystem* Pcg = UPCGSubsystem::GetInstance(EditorWorld()))
	{
		Pcg->FlushCache();
	}
	FTirFoliageResult Result;
	auto Fail = [&Result, &Log](const FString& Why)
	{
		Result.Warnings.Add(TEXT("foliage was not placed: ") + Why);
		Log.Add(TEXT("WARNING: foliage was not placed: ") + Why);
		return Result;
	};
	const TSharedPtr<FJsonObject>& M = Request.Manifest;
	double Version = 0;
	if (!M.IsValid() || !M->TryGetNumberField(TEXT("format_version"), Version) || Version != FormatVersion)
	{
		return Fail(FString::Printf(TEXT("foliage.json format_version %s is not %d; update the plugin"), *PyG(Version), FormatVersion));
	}
	const TSharedPtr<FJsonObject>* Extent = nullptr;
	double Origin[2], Size[2], Res[2];
	if (!M->TryGetObjectField(TEXT("extent"), Extent) || !NumberAt(*Extent, TEXT("origin_m"), 0, Origin[0]) || !NumberAt(*Extent, TEXT("origin_m"), 1, Origin[1])
		|| !NumberAt(*Extent, TEXT("size_m"), 0, Size[0]) || !NumberAt(*Extent, TEXT("size_m"), 1, Size[1]) || !NumberAt(M, TEXT("height_res"), 0, Res[0])
		|| !NumberAt(M, TEXT("height_res"), 1, Res[1]) || Size[0] <= 0 || Size[1] <= 0 || Res[0] < 2 || Res[1] < 2)
	{
		return Fail(TEXT("foliage.json has no usable extent or height_res"));
	}
	double S = 1.0;
	const TSharedPtr<FJsonObject>* Ue = nullptr;
	if (M->TryGetObjectField(TEXT("ue"), Ue))
	{
		(*Ue)->TryGetNumberField(TEXT("scale"), S);
	}
	if (!(S >= MinScale && S <= MaxScale))
	{
		return Fail(FString::Printf(TEXT("ue.scale = %s is out of range"), *PyG(S)));
	}
	TArray<FTirFoliageLayer> Layers;
	const TArray<TSharedPtr<FJsonValue>>* LayerValues = nullptr;
	if (M->TryGetArrayField(TEXT("layers"), LayerValues))
	{
		for (const TSharedPtr<FJsonValue>& V : *LayerValues)
		{
			const TSharedPtr<FJsonObject>* LO = nullptr;
			if (!V->TryGetObject(LO))
			{
				continue;
			}
			FTirFoliageLayer L;
			double Index = -1;
			(*LO)->TryGetNumberField(TEXT("index"), Index);
			L.Index = static_cast<int32>(Index);
			(*LO)->TryGetStringField(TEXT("name"), L.Name);
			(*LO)->TryGetStringField(TEXT("kind"), L.Kind);
			(*LO)->TryGetStringField(TEXT("map"), L.Map);
			double Count = 0;
			(*LO)->TryGetNumberField(TEXT("instance_count"), Count);
			L.InstanceCount = static_cast<int64>(Count);
			if (L.Index >= 0 && L.Index < 64)
			{
				Layers.Add(L);
			}
		}
	}
	if (Layers.IsEmpty())
	{
		return Fail(TEXT("foliage.json lists no layers"));
	}
	FString InstancesRel = TEXT("instances.bin");
	const TSharedPtr<FJsonObject>* InstancesInfo = nullptr;
	if (M->TryGetObjectField(TEXT("instances"), InstancesInfo))
	{
		(*InstancesInfo)->TryGetStringField(TEXT("file"), InstancesRel);
	}
	FString InstancesPath, Error;
	if (!ResolveInside(Request.BundleFolder, InstancesRel, InstancesPath, Error))
	{
		return Fail(Error);
	}
	TArray<FTirFoliageInstance> Instances;
	if (!ReadInstances(InstancesPath, Instances, Error))
	{
		return Fail(Error);
	}
	ALandscape* Land = Request.Landscape;
	const FVector2D Corner = TerrainCorner(Land);
	// Tír's pixel centres sit at (i + 0.5) / n of the span; Unreal lays the height image's texel centres edge to edge
	// (docs/foliage/format.md "Placing instances in Unreal"), the same remap as the drawn-path splines.
	auto LandscapeM = [](double Rel, double Span, double N) { return (Rel / Span * N - 0.5) / (N - 1.0) * Span; };
	const double Cm = 100.0 * S;

	UTirFoliageLayers* MeshAsset = EnsureLayersAsset(Layers, Request.bSaveAssets, Log);
	FBox Bounds(ForceInit);
	TMap<int32, TArray<FPCGPoint>> Points;
	for (int32 I = 0; I < Instances.Num(); ++I)
	{
		const FTirFoliageInstance& D = Instances[I];
		const FVector Location(Corner.X + LandscapeM(D.XM - Origin[0], Size[0], Res[0]) * Cm, Corner.Y + LandscapeM(D.YM - Origin[1], Size[1], Res[1]) * Cm,
			D.ZM * Cm);
		// Tír's yaw turns +x towards +y; Unreal's yaw turns +X towards +Y, and the landscape maps x to X and y to Y
		// without a flip (the heightmap's row 0 is the south edge, as in Unreal), so the angle carries over as it is.
		FPCGPoint P(FTransform(FRotator(0.0, D.YawDeg, 0.0), Location, FVector(D.Scale * S)), 1.f,
			static_cast<int32>(HashCombineFast(D.Layer + 1, static_cast<uint32>(I))));
		Points.FindOrAdd(static_cast<int32>(D.Layer)).Add(P);
		Bounds += Location;
	}
	// The volumes cover the whole terrain, a little above and below its instances.
	const FVector Lo(Corner.X, Corner.Y, Bounds.IsValid ? Bounds.Min.Z - 1000.0 : Land->GetActorLocation().Z - 1000.0);
	const FVector Hi(Corner.X + Size[0] * Cm, Corner.Y + Size[1] * Cm, Bounds.IsValid ? Bounds.Max.Z + 3000.0 : Land->GetActorLocation().Z + 1000.0);
	const FBox VolumeBox(Lo, Hi);

	TSet<FString> Placed;
	for (const FTirFoliageLayer& L : Layers)
	{
		const FString LayerSlug = Slug(L.Name);
		if (Placed.Contains(LayerSlug))
		{
			Result.Warnings.Add(FString::Printf(TEXT("foliage layer %s has the same asset name as another layer and was left out"), *L.Name));
			continue;
		}
		Placed.Add(LayerSlug);
		FString MapPath, MapError;
		if (!L.Map.IsEmpty() && ResolveInside(Request.BundleFolder, L.Map, MapPath, MapError))
		{
			ImportDensity(MapPath, LayerSlug, Request.bSaveAssets, Result.Warnings, Log);
		}
		else if (!L.Map.IsEmpty())
		{
			Result.Warnings.Add(MapError);
		}
		// The layer's points, replaced on every push.
		const FString PointsDir = FString(FoliageDir) + TEXT("/Points");
		const FString PointsName = TEXT("PCGD_") + LayerSlug;
		UPCGDataAsset* PointsAsset = LoadTirAsset<UPCGDataAsset>(PointsDir + TEXT("/") + PointsName);
		if (!PointsAsset)
		{
			PointsAsset = NewAsset<UPCGDataAsset>(PointsDir, PointsName);
		}
		PointsAsset->Modify();
		UPCGPointData* Data = NewObject<UPCGPointData>(PointsAsset);
		const TArray<FPCGPoint>* LayerPoints = Points.Find(L.Index);
		Data->SetPoints(LayerPoints ? *LayerPoints : TArray<FPCGPoint>());
		PointsAsset->Data.TaggedData.Reset();
		FPCGTaggedData& Tagged = PointsAsset->Data.TaggedData.Emplace_GetRef();
		Tagged.Data = Data;
		Tagged.Pin = PCGPinConstants::DefaultOutputLabel;
		PointsAsset->Name = L.Name;
		PointsAsset->Description = FText::FromString(FString::Printf(TEXT("Tír foliage layer %s (%s): %d instances"), *L.Name, *L.Kind,
			LayerPoints ? LayerPoints->Num() : 0));
		PointsAsset->MarkPackageDirty();
		SaveTirAsset(PointsAsset, Request.bSaveAssets, Log);

		UPCGGraph* Graph = EnsureGraph(LayerSlug, PointsAsset, MeshesFor(MeshAsset, L.Name, L.Kind.IsEmpty() ? TEXT("custom") : L.Kind),
			Request.bSaveAssets, Log);
		APCGVolume* Volume = EnsureVolume(LayerSlug, L.Name, VolumeBox, Log);
		if (!Volume || !Volume->PCGComponent)
		{
			Result.Warnings.Add(FString::Printf(TEXT("foliage layer %s: the PCG volume could not be made"), *L.Name));
			continue;
		}
		UPCGComponent* Comp = Volume->PCGComponent;
		Comp->Modify();
		Comp->GenerationTrigger = EPCGComponentGenerationTrigger::GenerateOnDemand;
		if (Comp->GetGraph() != Graph)
		{
			Comp->SetGraph(Graph);
		}
		Comp->Generate(true);
		Result.Layers.Add(L.Name);
		Result.Instances += LayerPoints ? LayerPoints->Num() : 0;
		Log.Add(FString::Printf(TEXT("foliage layer %s: %d points, generating with %s"), *L.Name, LayerPoints ? LayerPoints->Num() : 0,
			*Graph->GetName()));
	}
	// Layers the push no longer has: their volumes (and what they generated) go; the assets stay.
	TArray<APCGVolume*> Stale;
	for (TActorIterator<APCGVolume> It(EditorWorld()); It; ++It)
	{
		for (const FName& Tag : It->Tags)
		{
			const FString T = Tag.ToString();
			if (T.StartsWith(VolumeTag) && !Placed.Contains(T.RightChop(FCString::Strlen(VolumeTag))))
			{
				Stale.Add(*It);
			}
		}
	}
	for (APCGVolume* V : Stale)
	{
		if (V->PCGComponent)
		{
			V->PCGComponent->CleanupLocalImmediate(true);
		}
		GEditor->GetEditorSubsystem<UEditorActorSubsystem>()->DestroyActor(V);
		Log.Add(TEXT("removed a foliage volume whose layer this push does not have"));
	}
	Result.bOk = !Result.Layers.IsEmpty();
	return Result;
}

int32 FTirPcgFoliageImporter::RebuildAll(FRunLog& Log)
{
	UTirFoliageLayers* MeshAsset = LoadTirAsset<UTirFoliageLayers>(LayersAsset);
	if (!MeshAsset)
	{
		return 0;
	}
	int32 Done = 0;
	for (TActorIterator<APCGVolume> It(EditorWorld()); It; ++It)
	{
		const bool bTir = It->Tags.ContainsByPredicate([](const FName& T) { return T.ToString().StartsWith(VolumeTag); });
		UPCGComponent* Comp = It->PCGComponent;
		UPCGGraph* Graph = Comp ? Cast<UPCGGraph>(Comp->GetGraph()) : nullptr;
		if (!bTir || !Graph)
		{
			continue;
		}
		UPCGLoadDataAssetSettings* Load = nullptr;
		UPCGStaticMeshSpawnerSettings* Spawner = nullptr;
		FindNodes(Graph, Load, Spawner);
		UPCGDataAsset* Points = Load ? Load->Asset.LoadSynchronous() : nullptr;
		if (!Spawner || !Points)
		{
			continue;
		}
		FString Kind = TEXT("custom");
		const FString Desc = Points->Description.ToString();
		int32 Open = INDEX_NONE, Close = INDEX_NONE;
		if (Desc.FindChar(TEXT('('), Open) && Desc.FindChar(TEXT(')'), Close) && Close > Open)
		{
			Kind = Desc.Mid(Open + 1, Close - Open - 1);
		}
		SetSpawnerMeshes(Spawner, MeshesFor(MeshAsset, Points->Name, Kind));
		Graph->ForceNotificationForEditor(EPCGChangeType::Settings);
		Graph->MarkPackageDirty();
		// The points have not changed, so clear what was generated and generate afresh with the new meshes.
		Comp->CleanupLocalImmediate(true);
		Comp->Generate(true);
		++Done;
	}
	Log.Add(FString::Printf(TEXT("rebuilt %d foliage layer(s) from %s"), Done, LayersAsset));
	return Done;
}
