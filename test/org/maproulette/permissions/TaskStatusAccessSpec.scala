package org.maproulette.permissions

import java.util.UUID

import org.maproulette.framework.model.{Challenge, Project, Task, User}
import org.maproulette.framework.util.{FrameworkHelper, TaskTag}
import play.api.Application

class TaskStatusAccessSpec(implicit val application: Application) extends FrameworkHelper {
  private var owner: User           = null
  private var mapper: User          = null
  private var ownerProject: Project = null
  private var challenge: Challenge  = null

  "Setting a task's status" should {
    "refuse deleted and disabled for a user without write access to the challenge" taggedAs TaskTag in {
      for (status <- Seq(Task.STATUS_DELETED, Task.STATUS_DISABLED)) {
        val task = newTask()
        an[IllegalAccessException] should be thrownBy this.taskDAL
          .setTaskStatus(List(task), status, fresh(mapper), Some(false))
        statusOf(task) mustEqual Task.STATUS_CREATED
      }
    }

    "refuse to reopen a deleted or disabled task for a user without write access" taggedAs TaskTag in {
      for (closed <- Seq(Task.STATUS_DELETED, Task.STATUS_DISABLED)) {
        val task = newTask()
        this.taskDAL.setTaskStatus(List(task), closed, fresh(owner), Some(false))
        an[IllegalAccessException] should be thrownBy this.taskDAL.setTaskStatus(
          List(this.taskDAL.retrieveById(task.id).get),
          Task.STATUS_CREATED,
          fresh(mapper),
          Some(false)
        )
        statusOf(task) mustEqual closed
      }
    }

    "allow a user with write access to close and reopen tasks" taggedAs TaskTag in {
      val task = newTask()
      this.taskDAL.setTaskStatus(List(task), Task.STATUS_DELETED, fresh(owner), Some(false))
      statusOf(task) mustEqual Task.STATUS_DELETED
      this.taskDAL.setTaskStatus(
        List(this.taskDAL.retrieveById(task.id).get),
        Task.STATUS_CREATED,
        fresh(owner),
        Some(false)
      )
      statusOf(task) mustEqual Task.STATUS_CREATED
    }

    "still allow any signed-in user to complete a task" taggedAs TaskTag in {
      val task = newTask()
      this.taskDAL.setTaskStatus(List(task), Task.STATUS_FIXED, fresh(mapper), Some(false))
      statusOf(task) mustEqual Task.STATUS_FIXED
    }
  }

  private def newTask(): Task =
    this.taskDAL.insert(
      this.getTestTask(UUID.randomUUID().toString, challenge.id),
      User.superUser
    )

  private def statusOf(task: Task): Int = this.taskDAL.retrieveById(task.id).get.status.get

  private def fresh(user: User): User = this.serviceManager.user.retrieve(user.id).get

  override implicit val projectTestName: String = "TaskStatusAccessSpecProject"

  override protected def beforeAll(): Unit = {
    super.beforeAll()
    owner = this.serviceManager.user.create(
      this.getTestUser(51234601, "TaskStatusOwner"),
      User.superUser
    )
    mapper = this.serviceManager.user.create(
      this.getTestUser(51234602, "TaskStatusMapper"),
      User.superUser
    )
    ownerProject = this.serviceManager.project.create(
      Project(-1, owner.osmProfile.id, "TaskStatusAccessSpec_owner"),
      owner
    )
    challenge = this.challengeDAL.insert(
      this.getTestChallenge("TaskStatusAccessSpec_owner", ownerProject.id),
      User.superUser
    )
  }

  override protected def afterAll(): Unit = {
    this.serviceManager.project.delete(ownerProject.id, User.superUser, true)
    super.afterAll()
  }
}
