use ade_phase0_verify::evidence::{
    ApproveCommand, ArbiterChannelEvidence, MountGeneration, RepoInstanceId, UserId,
};

fn main() {
    let _ = ArbiterChannelEvidence::<ApproveCommand> {
        command_id: 1,
        command_digest: [0; 32],
        user: UserId(1),
        repo_instance_id: RepoInstanceId(1),
        mount_generation: MountGeneration(1),
        _command: std::marker::PhantomData,
    };
}
